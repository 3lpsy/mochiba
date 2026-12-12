//! Hydration and server reconciliation for persisted uploaded session attachments.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_webui_model::{AttachmentUploadState, DraftAttachment};
use gatehouse_wire::{RequestId, SessionAttachment, SessionId};

/// Message shown when a persisted attachment was swept on the server before send.
pub const EXPIRED_ATTACHMENT_MESSAGE: &str = "Attachment expired: remove or re-attach";

/// Reconstructs a `Ready` composer `DraftAttachment` from persisted `SessionAttachment` metadata.
pub fn draft_attachment_from_persisted(meta: SessionAttachment) -> DraftAttachment {
    DraftAttachment {
        id: meta.attachment_id,
        name: meta.filename.clone(),
        mime: meta.media_type.clone(),
        kind: meta.kind,
        byte_size: meta.byte_size,
        state: AttachmentUploadState::Ready { meta },
    }
}

/// Marks any `Ready` attachments for `session` missing from the server list as failed/expired.
pub fn apply_server_attachment_reconciliation(
    list: &mut [DraftAttachment],
    session: SessionId,
    live_ids: &BTreeSet<RequestId>,
) -> usize {
    let mut expired = 0;
    for item in list {
        if let AttachmentUploadState::Ready { meta } = &item.state
            && meta.session_id == session
            && !live_ids.contains(&meta.attachment_id)
        {
            item.state = AttachmentUploadState::Failed {
                message: EXPIRED_ATTACHMENT_MESSAGE.to_owned(),
            };
            expired += 1;
        }
    }
    expired
}

/// Fetches live attachments for `session` and marks any swept persisted drafts as expired.
pub async fn reconcile_session_attachments(
    client: &Client,
    session: SessionId,
    mut items: Signal<Vec<DraftAttachment>>,
) {
    let has_ready_for_session = items.try_read().is_ok_and(|list| {
        list.iter().any(|item| {
            matches!(
                &item.state,
                AttachmentUploadState::Ready { meta } if meta.session_id == session
            )
        })
    });
    if !has_ready_for_session {
        return;
    }
    let Ok(live) = client.list_attachments(session).await else {
        return;
    };
    let live_ids: BTreeSet<RequestId> = live.into_iter().map(|att| att.attachment_id).collect();
    if let Ok(mut list) = items.try_write() {
        apply_server_attachment_reconciliation(&mut list, session, &live_ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::AttachmentKind;

    fn sample_meta(session_id: SessionId, filename: &str) -> SessionAttachment {
        SessionAttachment {
            attachment_id: RequestId::new(),
            session_id,
            filename: filename.to_owned(),
            media_type: "text/plain".to_owned(),
            kind: AttachmentKind::Text,
            byte_size: 64,
            sha256: "c".repeat(64),
            width: None,
            height: None,
            has_preview: false,
            created_at_unix_seconds: 1_760_000_000,
        }
    }

    #[test]
    fn swept_server_attachment_transitions_to_failed_expired() {
        let session = SessionId::new();
        let kept = sample_meta(session, "live.txt");
        let swept = sample_meta(session, "expired.txt");
        let mut drafts = vec![
            draft_attachment_from_persisted(kept.clone()),
            draft_attachment_from_persisted(swept.clone()),
        ];
        let live = BTreeSet::from([kept.attachment_id]);
        let expired = apply_server_attachment_reconciliation(&mut drafts, session, &live);
        assert_eq!(expired, 1);
        assert!(drafts[0].is_ready());
        assert_eq!(
            drafts[1].state,
            AttachmentUploadState::Failed {
                message: EXPIRED_ATTACHMENT_MESSAGE.to_owned(),
            }
        );
    }
}
