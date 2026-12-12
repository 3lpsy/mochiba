//! Attachment removal, bulk clearing, and pre-session batch upload after session launch.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_webui_model::{
    AttachmentUploadState, DraftAttachment, begin_draft_attachment_upload,
    finish_draft_attachment_upload, migrate_draft_attachments_for_session,
    update_draft_attachment_progress,
};
use gatehouse_wire::{RequestId, SessionId};

use super::pump::{pump_uploads, start_xhr_upload};
use crate::handles::AttachmentHandles;

/// Returns true when any saved stash entry still references `attachment_id`.
fn is_referenced_by_stash(attachment_id: RequestId) -> bool {
    try_use_context::<Signal<mochiba_webui_provider_workbench::ComposerStashStore>>()
        .is_some_and(|stash| stash.read().is_attachment_referenced(attachment_id))
}

/// Removes an attachment, aborting any in-flight XHR or deleting an already-uploaded draft.
pub fn remove_attachment(
    id: RequestId,
    client: &Client,
    session: Option<SessionId>,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
) {
    let uploaded_id = {
        let Ok(mut list) = items.try_write() else {
            return;
        };
        let meta_id = list
            .iter()
            .find(|item| item.id == id)
            .and_then(|item| match &item.state {
                AttachmentUploadState::Ready { meta } => Some(meta.attachment_id),
                _ => None,
            });
        list.retain(|item| item.id != id);
        meta_id
    };
    handles.remove(id);
    if let (Some(session_id), Some(att_id)) = (session, uploaded_id)
        && !is_referenced_by_stash(att_id)
    {
        let api = client.clone();
        spawn(async move {
            let _ = api.delete_attachment(session_id, att_id).await;
        });
    }
    if let Some(session_id) = session {
        pump_uploads(client, session_id, items, handles);
    }
}

/// Clears all composer attachments, aborting in-flight XHRs and deleting uploaded drafts.
pub fn clear_all_attachments(
    client: Client,
    session: Option<SessionId>,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
) {
    let Ok(mut list) = items.try_write() else {
        return;
    };
    let removed = std::mem::take(&mut *list);
    drop(list);
    let ids: Vec<RequestId> = removed.iter().map(|item| item.id).collect();
    handles.remove_all(&ids);
    if let Some(session_id) = session {
        let ready_ids: Vec<RequestId> = removed
            .into_iter()
            .filter_map(|item| match item.state {
                AttachmentUploadState::Ready { meta }
                    if !is_referenced_by_stash(meta.attachment_id) =>
                {
                    Some(meta.attachment_id)
                }
                _ => None,
            })
            .collect();
        if !ready_ids.is_empty() {
            spawn(async move {
                for att_id in ready_ids {
                    let _ = client.delete_attachment(session_id, att_id).await;
                }
            });
        }
    }
}

/// Uploads all queued or migrated attachments for `session` and returns their IDs.
pub async fn upload_all_for_session(
    client: &Client,
    session: SessionId,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
) -> Result<Vec<RequestId>, String> {
    let pending: Vec<(RequestId, String)> = {
        let Ok(mut list) = items.try_write() else {
            return Err("Attachment state is no longer active.".into());
        };
        migrate_draft_attachments_for_session(&mut list, session);
        list.iter_mut()
            .filter_map(|item| {
                if matches!(
                    &item.state,
                    AttachmentUploadState::Ready { meta } if meta.session_id == session
                ) {
                    None
                } else {
                    item.state = AttachmentUploadState::Queued;
                    Some((item.id, item.name.clone()))
                }
            })
            .collect()
    };

    for (id, filename) in pending {
        let Some(blob) = handles.blob(id) else {
            return Err(format!("`{filename}` is no longer available to upload."));
        };
        let attempt = RequestId::new();
        if let Ok(mut guard) = items.try_write() {
            let _ = begin_draft_attachment_upload(&mut guard, id, attempt);
        }
        let progress_items = items;
        let (handle, fut) =
            start_xhr_upload(client, session, filename, id, blob, move |sent, total| {
                let mut list = progress_items;
                if let Ok(mut guard) = list.try_write() {
                    let _ = update_draft_attachment_progress(&mut guard, id, attempt, sent, total);
                }
            });
        handles.set_abort(id, handle);
        let outcome = fut.await;
        handles.clear_abort(id);
        match outcome {
            Ok(meta) => {
                if let Ok(mut guard) = items.try_write() {
                    let _ = finish_draft_attachment_upload(&mut guard, id, attempt, Ok(meta));
                }
            }
            Err(err) => {
                let msg = err.to_string();
                if let Ok(mut guard) = items.try_write() {
                    let _ =
                        finish_draft_attachment_upload(&mut guard, id, attempt, Err(msg.clone()));
                }
                return Err(msg);
            }
        }
    }

    let ids: Vec<RequestId> = items
        .try_read()
        .map(|list| {
            list.iter()
                .filter_map(|item| match &item.state {
                    AttachmentUploadState::Ready { meta } if meta.session_id == session => {
                        Some(meta.attachment_id)
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ids)
}

/// Uploads a snapshotted attachment slice without touching live composer signals and frees all handles.
pub async fn upload_snapshot_for_session(
    client: &Client,
    session: SessionId,
    attached: &[DraftAttachment],
    handles: &AttachmentHandles,
) -> Result<Vec<RequestId>, String> {
    let snapshotted_ids: Vec<RequestId> = attached.iter().map(|item| item.id).collect();
    let mut uploaded_ids = Vec::with_capacity(attached.len());

    for item in attached {
        if let AttachmentUploadState::Ready { meta } = &item.state
            && meta.session_id == session
        {
            uploaded_ids.push(meta.attachment_id);
            continue;
        }
        let Some(blob) = handles.blob(item.id) else {
            handles.remove_all(&snapshotted_ids);
            return Err(format!("`{}` is no longer available to upload.", item.name));
        };
        let (handle, fut) =
            start_xhr_upload(client, session, item.name.clone(), item.id, blob, |_, _| {});
        handles.set_abort(item.id, handle);
        let outcome = fut.await;
        handles.clear_abort(item.id);
        match outcome {
            Ok(meta) => uploaded_ids.push(meta.attachment_id),
            Err(err) => {
                handles.remove_all(&snapshotted_ids);
                return Err(err.to_string());
            }
        }
    }

    handles.remove_all(&snapshotted_ids);
    Ok(uploaded_ids)
}
