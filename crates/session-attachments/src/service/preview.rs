//! Bounded inline LLM image preview loader for raster PNG/JPEG/WebP attachments.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    EnsureValid, ImageAttachment, MAX_ATTACHMENT_PREVIEW_BYTES, RequestId, SessionId,
};
use mochiba_state::{Gatehouse, Principal, ServerError};

use super::spec::{KIND_ATTACHMENTS, StoredAttachment};

pub(super) async fn load_preview_inner(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    attachment_id: RequestId,
) -> Result<Option<ImageAttachment>, ServerError> {
    let (_, stored): (_, StoredAttachment) = server
        .document(KIND_ATTACHMENTS, &format!("{session}-{attachment_id}"))
        .await?;
    if stored.owner_id != actor.actor_id || stored.attachment.session_id != session {
        return Err(ServerError::Forbidden);
    }
    if !matches!(
        stored.attachment.media_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp"
    ) {
        return Ok(None);
    }
    let store = server.attachments()?;
    let (mut file, size, media_type) = if stored.attachment.has_preview {
        let (file, size) = store.open_preview(session, attachment_id).await?;
        let mime = stored
            .preview_media_type
            .unwrap_or_else(|| "image/jpeg".into());
        (file, size, mime)
    } else if stored.attachment.byte_size <= MAX_ATTACHMENT_PREVIEW_BYTES as u64 {
        let (file, size) = store.open_blob(session, attachment_id).await?;
        (file, size, stored.attachment.media_type)
    } else {
        return Ok(None);
    };
    if size == 0 || size > MAX_ATTACHMENT_PREVIEW_BYTES as u64 {
        return Err(ServerError::Invalid);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).map_err(|_| ServerError::Invalid)?);
    tokio::io::AsyncReadExt::read_to_end(&mut file, &mut bytes)
        .await
        .map_err(|_| ServerError::Unavailable)?;
    let image = ImageAttachment {
        image_id: attachment_id,
        media_type,
        data_base64: STANDARD.encode(bytes),
    };
    image.ensure_valid().map_err(|_| ServerError::Invalid)?;
    Ok(Some(image))
}
