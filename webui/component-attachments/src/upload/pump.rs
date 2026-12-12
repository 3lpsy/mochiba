//! Parallel XHR attachment upload scheduler and per-item retry.

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, UploadFuture, UploadHandle};
use gatehouse_webui_model::{
    AttachmentUploadState, DraftAttachment, begin_draft_attachment_upload,
    finish_draft_attachment_upload, update_draft_attachment_progress,
};
use gatehouse_wire::{RequestId, SessionId};

use crate::handles::AttachmentHandles;

const MAX_CONCURRENT_UPLOADS: usize = 3;

/// Starts queued attachment uploads up to `MAX_CONCURRENT_UPLOADS` (3) in parallel.
pub fn pump_uploads(
    client: &Client,
    session: SessionId,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
) {
    loop {
        let Ok(list) = items.try_read() else {
            break;
        };
        let active_count = list.iter().filter(|item| item.is_uploading()).count();
        let next_item = list
            .iter()
            .find(|item| item.is_queued())
            .map(|item| (item.id, item.name.clone()));
        drop(list);

        if active_count >= MAX_CONCURRENT_UPLOADS {
            break;
        }
        let Some((id, filename)) = next_item else {
            break;
        };
        let Some(blob) = handles.blob(id) else {
            let attempt = RequestId::new();
            if let Ok(mut list) = items.try_write() {
                let _ = begin_draft_attachment_upload(&mut list, id, attempt);
                let _ = finish_draft_attachment_upload(
                    &mut list,
                    id,
                    attempt,
                    Err(
                        "Attachment data is no longer in browser memory. Re-attach the file."
                            .into(),
                    ),
                );
            }
            continue;
        };

        let attempt = RequestId::new();
        let Ok(mut list) = items.try_write() else {
            break;
        };
        if begin_draft_attachment_upload(&mut list, id, attempt).is_err() {
            break;
        }
        drop(list);

        let progress_items = items;
        let (handle, fut) =
            start_xhr_upload(client, session, filename, id, blob, move |sent, total| {
                let mut list = progress_items;
                if let Ok(mut guard) = list.try_write() {
                    let _ = update_draft_attachment_progress(&mut guard, id, attempt, sent, total);
                }
            });
        handles.set_abort(id, handle);

        let next_client = client.clone();
        let next_handles = handles.clone();
        spawn(async move {
            let outcome = fut.await;
            next_handles.clear_abort(id);
            let mapped = outcome.map_err(|err| err.to_string());
            if let Ok(mut guard) = items.try_write() {
                let _ = finish_draft_attachment_upload(&mut guard, id, attempt, mapped);
            } else {
                return;
            }
            pump_uploads(&next_client, session, items, &next_handles);
        });
    }
}

/// Retries a failed attachment reusing the exact same `RequestId` for idempotent upload.
pub fn retry_attachment(
    id: RequestId,
    client: &Client,
    session: Option<SessionId>,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
) {
    if let Ok(mut list) = items.try_write()
        && let Some(entry) = list.iter_mut().find(|item| item.id == id)
    {
        entry.state = AttachmentUploadState::Queued;
    }
    if let Some(session_id) = session {
        pump_uploads(client, session_id, items, handles);
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn start_xhr_upload(
    client: &Client,
    session: SessionId,
    filename: String,
    id: RequestId,
    blob: web_sys::Blob,
    on_progress: impl Fn(u64, u64) + 'static,
) -> (UploadHandle, UploadFuture) {
    client.upload_attachment_file(session, filename, Some(id), None, blob, on_progress)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn start_xhr_upload(
    client: &Client,
    session: SessionId,
    filename: String,
    id: RequestId,
    _blob: web_sys::Blob,
    on_progress: impl Fn(u64, u64) + 'static,
) -> (UploadHandle, UploadFuture) {
    client.upload_attachment_file(session, filename, Some(id), None, on_progress)
}
