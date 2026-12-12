use gatehouse_wire::{
    ImageAttachment, MAX_INLINE_PROVIDER_IMAGES, MessageAttachment, RequestId, SessionAttachment,
    SessionId, TextAttachment, TurnId,
};
use mochiba_session_attachments::SessionAttachments as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::collections::BTreeSet;

use super::stage::{
    assemble_message_text, is_within_rich_message_limit, stage_to_workspace, staged_target_path,
    try_inline_small_text,
};

pub(crate) struct ResolvedAttachments {
    pub text: String,
    pub images: Vec<ImageAttachment>,
    pub message_attachments: Vec<MessageAttachment>,
    pub fingerprints: Vec<(RequestId, String)>,
}

pub(crate) struct ResolveRequest<'a> {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub base_text: String,
    pub images: Vec<ImageAttachment>,
    pub attachment_ids: &'a [RequestId],
    pub stage_attachments: bool,
}

pub(crate) async fn resolve_message_attachments(
    server: &Gatehouse,
    actor: &Principal,
    input: ResolveRequest<'_>,
) -> Result<ResolvedAttachments, ServerError> {
    let ResolveRequest {
        session_id,
        turn_id,
        base_text,
        mut images,
        attachment_ids,
        stage_attachments,
    } = input;

    let legacy_image_count = images.len();
    let metas = load_unique_metas(server, actor, session_id, attachment_ids).await?;
    let mut message_attachments = Vec::with_capacity(metas.len());
    let mut fingerprints = Vec::with_capacity(metas.len());
    let mut staged_manifest: Vec<(String, String, u64)> = Vec::new();
    let mut fallback_text_files: Vec<TextAttachment> = Vec::new();

    for meta in &metas {
        fingerprints.push((meta.attachment_id, meta.sha256.clone()));
        let mut is_inline_image = false;
        let is_raster = matches!(
            meta.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        );
        if is_raster
            && images.len() < MAX_INLINE_PROVIDER_IMAGES
            && let Some(preview) = server
                .load_preview_image(actor, session_id, meta.attachment_id)
                .await?
        {
            images.push(preview);
            if is_within_rich_message_limit(turn_id, &base_text, &images) {
                is_inline_image = true;
            } else {
                images.pop();
            }
        }

        let needs_staging = !is_inline_image || meta.has_preview;
        let mut staged_path = None;
        if needs_staging && stage_attachments {
            let target = staged_target_path(meta);
            match stage_to_workspace(server, actor, session_id, meta, &target).await {
                Ok(path) => {
                    staged_manifest.push((path.clone(), meta.media_type.clone(), meta.byte_size));
                    staged_path = Some(path);
                }
                Err(_) if is_inline_image => {}
                Err(_) => {
                    try_inline_small_text(
                        server,
                        actor,
                        session_id,
                        meta,
                        &mut fallback_text_files,
                    )
                    .await?;
                }
            }
        } else if !is_inline_image {
            try_inline_small_text(server, actor, session_id, meta, &mut fallback_text_files)
                .await?;
        }

        message_attachments.push(MessageAttachment {
            attachment_id: meta.attachment_id,
            filename: meta.filename.clone(),
            media_type: meta.media_type.clone(),
            kind: meta.kind,
            byte_size: meta.byte_size,
            width: meta.width,
            height: meta.height,
            staged_path,
        });
    }

    let text = assemble_and_spill_previews(
        server,
        actor,
        session_id,
        turn_id,
        &base_text,
        &fallback_text_files,
        &mut staged_manifest,
        &metas,
        &mut message_attachments,
        &mut images,
        legacy_image_count,
        stage_attachments,
    )
    .await?;

    Ok(ResolvedAttachments {
        text,
        images,
        message_attachments,
        fingerprints,
    })
}

#[allow(clippy::too_many_arguments)]
async fn assemble_and_spill_previews(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    turn_id: TurnId,
    base_text: &str,
    fallback_text_files: &[TextAttachment],
    staged_manifest: &mut Vec<(String, String, u64)>,
    metas: &[SessionAttachment],
    message_attachments: &mut [MessageAttachment],
    images: &mut Vec<ImageAttachment>,
    legacy_image_count: usize,
    stage_attachments: bool,
) -> Result<String, ServerError> {
    let mut text = assemble_message_text(base_text, fallback_text_files, staged_manifest)?;
    // Re-check assembled rich message against MAX_RICH_MESSAGE_BYTES; spill trailing previews to workspace staging.
    while images.len() > legacy_image_count && !is_within_rich_message_limit(turn_id, &text, images)
    {
        let Some(spilled) = images.pop() else {
            break;
        };
        if let Some(pos) = message_attachments
            .iter()
            .position(|a| a.attachment_id == spilled.image_id)
            && message_attachments[pos].staged_path.is_none()
        {
            if !stage_attachments {
                return Err(ServerError::Invalid);
            }
            let meta = &metas[pos];
            let target = staged_target_path(meta);
            let path = stage_to_workspace(server, actor, session_id, meta, &target).await?;
            staged_manifest.push((path.clone(), meta.media_type.clone(), meta.byte_size));
            message_attachments[pos].staged_path = Some(path);
            text = assemble_message_text(base_text, fallback_text_files, staged_manifest)?;
        }
    }
    if !images.is_empty() && !is_within_rich_message_limit(turn_id, &text, images) {
        return Err(ServerError::Invalid);
    }
    Ok(text)
}

async fn load_unique_metas(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    attachment_ids: &[RequestId],
) -> Result<Vec<SessionAttachment>, ServerError> {
    let mut seen = BTreeSet::new();
    let mut metas = Vec::with_capacity(attachment_ids.len());
    for att_id in attachment_ids {
        if !seen.insert(*att_id) {
            continue;
        }
        metas.push(
            server
                .get_attachment_meta(actor, session_id, *att_id)
                .await?,
        );
    }
    Ok(metas)
}
