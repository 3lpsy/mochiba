use bytes::Bytes;
use futures_util::{Stream, StreamExt as _};
use gatehouse_wire::{
    EnsureValid, MAX_ATTACHMENT_FILE_BYTES, RequestId, SessionAttachment, SessionId,
    is_valid_attachment_filename, is_valid_sha256_hex,
};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    attachments::FinishedBlob,
    service::{change, now},
};
use subtle::ConstantTimeEq as _;

use crate::access::ensure_write_access;
use crate::detect::DetectedMedia;
use crate::service::{
    AttachmentQuota, KIND_ATTACHMENTS, KIND_COUNTS, MAX_SESSION_ATTACHMENT_BYTES,
    MAX_SESSION_ATTACHMENTS, StoredAttachment,
};

struct VerifiedUpload {
    id: RequestId,
    filename: String,
    detected: DetectedMedia,
    width: Option<u32>,
    height: Option<u32>,
    preview: Option<(Vec<u8>, &'static str)>,
    finished: FinishedBlob,
}

pub(crate) async fn upload_stream<S, E>(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    filename: String,
    attachment_id: Option<RequestId>,
    expected_sha256: Option<String>,
    mut stream: S,
) -> Result<SessionAttachment, ServerError>
where
    S: Stream<Item = Result<Bytes, E>> + Send + Unpin,
    E: Send,
{
    if !is_valid_attachment_filename(&filename) {
        return Err(ServerError::Invalid);
    }
    if let Some(expected) = &expected_sha256
        && !is_valid_sha256_hex(expected)
    {
        return Err(ServerError::Invalid);
    }
    let id = attachment_id.unwrap_or_default();
    id.ensure_valid().map_err(|_| ServerError::Invalid)?;
    ensure_write_access(server, actor, session).await?;
    // Pre-check quota before streaming up to 50 MiB to disk; re-checked under mutation lock on commit.
    let pre_quota = load_quota(server, session).await?;
    let remaining_budget = MAX_SESSION_ATTACHMENT_BYTES.saturating_sub(pre_quota.total_bytes);
    if pre_quota.count >= MAX_SESSION_ATTACHMENTS || remaining_budget == 0 {
        // Allow idempotent replay of an already-stored attachment even at quota ceiling.
        let key = format!("{session}-{id}");
        if server.store.get(KIND_ATTACHMENTS, &key).await?.is_none() {
            return Err(ServerError::Conflict);
        }
    }

    let blob_store = server.attachments()?;
    let max_stream = MAX_ATTACHMENT_FILE_BYTES.min(remaining_budget.max(1));
    let mut staged = blob_store.begin_blob(session, max_stream).await?;
    while let Some(item) = stream.next().await {
        let Ok(chunk) = item else {
            return Err(ServerError::Invalid);
        };
        if !chunk.is_empty() {
            staged.write_chunk(&chunk).await?;
        }
    }
    let finished = staged.finish().await?;
    if finished.byte_size == 0 {
        return Err(ServerError::Invalid);
    }
    if let Some(expected) = &expected_sha256
        && !bool::from(finished.sha256.as_bytes().ct_eq(expected.as_bytes()))
    {
        return Err(ServerError::Invalid);
    }

    let detected = crate::detect::classify(&filename, &finished.prefix)?;
    if finished.byte_size > detected.kind.max_bytes() {
        return Err(ServerError::Invalid);
    }

    let (width, height, preview) = if detected.is_raster_previewable {
        let _permit = server
            .raster_decode_slots
            .acquire()
            .await
            .map_err(|_| ServerError::Unavailable)?;
        let temp_path = finished.temp_path()?.to_path_buf();
        let mime = detected.media_type;
        let size = finished.byte_size;
        let inspected = tokio::task::spawn_blocking(move || {
            crate::raster::inspect_and_preview(&temp_path, mime, size)
        })
        .await
        .map_err(|_| ServerError::Unavailable)??;
        (
            Some(inspected.width),
            Some(inspected.height),
            inspected.preview,
        )
    } else {
        (detected.width, detected.height, None)
    };

    commit_upload(
        server,
        actor,
        session,
        VerifiedUpload {
            id,
            filename,
            detected,
            width,
            height,
            preview,
            finished,
        },
    )
    .await
}

async fn load_quota(
    server: &Gatehouse,
    session: SessionId,
) -> Result<AttachmentQuota, ServerError> {
    let Some(doc) = server.store.get(KIND_COUNTS, &session.to_string()).await? else {
        return Ok(AttachmentQuota::default());
    };
    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)
}

async fn commit_upload(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    upload: VerifiedUpload,
) -> Result<SessionAttachment, ServerError> {
    let blob_store = server.attachments()?;
    let _guard = server.mutation.lock().await;
    ensure_write_access(server, actor, session).await?;
    let key = format!("{session}-{}", upload.id);
    if let Some(existing_doc) = server.store.get(KIND_ATTACHMENTS, &key).await? {
        let existing: StoredAttachment =
            serde_json::from_value(existing_doc.value).map_err(|_| ServerError::Unavailable)?;
        if existing.owner_id == actor.actor_id
            && existing.attachment.session_id == session
            && existing.attachment.sha256 == upload.finished.sha256
            && existing.attachment.filename == upload.filename
        {
            return Ok(existing.attachment);
        }
        return Err(ServerError::Conflict);
    }

    let counter_doc = server.store.get(KIND_COUNTS, &session.to_string()).await?;
    let quota: AttachmentQuota = match &counter_doc {
        Some(doc) => {
            serde_json::from_value(doc.value.clone()).map_err(|_| ServerError::Unavailable)?
        }
        None => AttachmentQuota::default(),
    };
    let next_bytes = quota
        .total_bytes
        .checked_add(upload.finished.byte_size)
        .ok_or(ServerError::Conflict)?;
    if quota.count >= MAX_SESSION_ATTACHMENTS || next_bytes > MAX_SESSION_ATTACHMENT_BYTES {
        return Err(ServerError::Conflict);
    }

    let (has_preview, preview_media_type) =
        if let Some((preview_bytes, preview_mime)) = upload.preview {
            blob_store
                .write_preview(session, upload.id, &preview_bytes)
                .await?;
            (true, Some(preview_mime.to_owned()))
        } else {
            (false, None)
        };
    let byte_size = upload.finished.byte_size;
    let sha256 = upload.finished.sha256.clone();

    let commit_result: Result<SessionAttachment, ServerError> = async {
        upload
            .finished
            .commit(&blob_store.blob_path(session, upload.id))
            .await?;
        let attachment = SessionAttachment {
            attachment_id: upload.id,
            session_id: session,
            filename: upload.filename,
            media_type: upload.detected.media_type.to_owned(),
            kind: upload.detected.kind,
            byte_size,
            sha256,
            width: upload.width,
            height: upload.height,
            has_preview,
            created_at_unix_seconds: now(),
        };
        attachment
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        let stored = StoredAttachment {
            owner_id: actor.actor_id,
            attachment: attachment.clone(),
            preview_media_type,
            is_referenced: false,
        };
        let next_quota = AttachmentQuota {
            count: quota.count + 1,
            total_bytes: next_bytes,
        };
        server
            .store
            .apply(vec![
                change(KIND_ATTACHMENTS, &key, None, &stored)?,
                change(
                    KIND_COUNTS,
                    &session.to_string(),
                    counter_doc.map(|d| d.revision),
                    &next_quota,
                )?,
            ])
            .await?;
        Ok(attachment)
    }
    .await;

    if commit_result.is_err() {
        let _ = blob_store.remove_attachment(session, upload.id).await;
    }
    commit_result
}
