use gatehouse_wire::{
    AttachmentKind, FilesystemOperation, FilesystemRequest, FilesystemResponse, ImageAttachment,
    MAX_INLINE_TEXT_PASTE_BYTES, MAX_RICH_MESSAGE_BYTES, MAX_RICH_TEXT_BYTES, RequestId,
    STAGED_ATTACHMENTS_DIR, SessionAttachment, SessionId, TextAttachment, TurnId,
    is_protected_workspace_name,
};
use mochiba_filesystem::FilesystemRequests as _;
use mochiba_session_attachments::SessionAttachments as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use orch_control::FilesystemOutcome;
use std::fmt::Write as _;
use std::time::Duration;
use tokio::io::AsyncReadExt as _;

const STAGE_TIMEOUT: Duration = Duration::from_mins(2);

pub(super) fn assemble_message_text(
    base_text: &str,
    fallback_text_files: &[TextAttachment],
    staged_manifest: &[(String, String, u64)],
) -> Result<String, ServerError> {
    let mut text = if fallback_text_files.is_empty() {
        base_text.to_owned()
    } else {
        gatehouse_wire::message_with_files(base_text.to_owned(), fallback_text_files)
            .map_err(|_| ServerError::Invalid)?
    };
    if !staged_manifest.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("[Attached files in workspace]\n");
        for (path, mime, size) in staged_manifest {
            let _ = writeln!(&mut text, "- {path} ({mime}, {size} bytes)");
        }
    }
    Ok(text)
}

pub(super) fn is_within_rich_message_limit(
    turn_id: TurnId,
    text: &str,
    images: &[ImageAttachment],
) -> bool {
    if text.len() > MAX_RICH_TEXT_BYTES {
        return false;
    }
    let probe = gatehouse_wire::HarnessCommand::SendRichMessage {
        turn_id,
        text: text.to_owned(),
        images: images.to_vec(),
    };
    serde_json::to_vec(&probe).is_ok_and(|bytes| bytes.len() <= MAX_RICH_MESSAGE_BYTES)
}

pub(super) async fn try_inline_small_text(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    meta: &SessionAttachment,
    fallback: &mut Vec<TextAttachment>,
) -> Result<(), ServerError> {
    let is_text_kind = matches!(
        meta.kind,
        AttachmentKind::Text
            | AttachmentKind::Code
            | AttachmentKind::Markdown
            | AttachmentKind::Json
            | AttachmentKind::Csv
            | AttachmentKind::Html
            | AttachmentKind::Svg
    );
    if !is_text_kind || meta.byte_size > MAX_INLINE_TEXT_PASTE_BYTES as u64 {
        return Err(ServerError::Invalid);
    }
    let (_, mut file, size) = server
        .open_attachment_blob(actor, session_id, meta.attachment_id)
        .await?;
    if size > MAX_INLINE_TEXT_PASTE_BYTES as u64 {
        return Err(ServerError::Invalid);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).map_err(|_| ServerError::Invalid)?);
    file.read_to_end(&mut bytes)
        .await
        .map_err(|_| ServerError::Unavailable)?;
    let text = String::from_utf8(bytes).map_err(|_| ServerError::Invalid)?;
    fallback.push(TextAttachment {
        name: meta.filename.clone(),
        text,
    });
    Ok(())
}

pub(super) fn staged_target_path(meta: &SessionAttachment) -> String {
    let short_id: String = meta
        .attachment_id
        .to_string()
        .chars()
        .filter(|c| *c != '-')
        .take(8)
        .collect();
    let mut clean = String::with_capacity(meta.filename.len().min(180));
    for ch in meta.filename.chars() {
        if clean.len() >= 180 {
            break;
        }
        if ch == '/' || ch == '\\' || ch.is_control() || ch == '\0' {
            clean.push('_');
        } else {
            clean.push(ch);
        }
    }
    let trimmed = clean.trim_matches('.');
    let leaf = if trimmed.is_empty() || is_protected_workspace_name(trimmed) {
        "file"
    } else {
        trimmed
    };
    format!("{STAGED_ATTACHMENTS_DIR}/{short_id}-{leaf}")
}

pub(super) async fn stage_to_workspace(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    meta: &SessionAttachment,
    target_path: &str,
) -> Result<String, ServerError> {
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: actor.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: target_path.to_owned(),
        operation: FilesystemOperation::StageAttachment {
            attachment_id: meta.attachment_id,
            target_path: target_path.to_owned(),
            expected_size: meta.byte_size,
            expected_sha256: meta.sha256.clone(),
        },
    };
    let record = server.request_filesystem(actor, request).await?;
    let deadline = tokio::time::Instant::now() + STAGE_TIMEOUT;
    loop {
        let notified = server.changed.notified();
        let current = server
            .filesystem_result(
                actor,
                &session_id.to_string(),
                &record.request.request_id.to_string(),
            )
            .await?;
        if let Some(outcome) = current.outcome {
            return match outcome {
                FilesystemOutcome::Success {
                    response: FilesystemResponse::AttachmentStaged { path, .. },
                } => Ok(path),
                _ => Err(ServerError::Unavailable),
            };
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(ServerError::Unavailable);
        }
        let _ =
            tokio::time::timeout((deadline - now).min(Duration::from_millis(500)), notified).await;
    }
}
