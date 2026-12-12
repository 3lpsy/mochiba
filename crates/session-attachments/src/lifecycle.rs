use gatehouse_store::Change;
use gatehouse_wire::SessionId;
use mochiba_state::{
    Gatehouse, ServerError,
    service::{change, now},
};
use std::time::Duration;

use crate::service::{AttachmentQuota, KIND_ATTACHMENTS, KIND_COUNTS, StoredAttachment};

const STORE_BATCH_LIMIT: usize = 100;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SweepStats {
    pub stale_temps: usize,
    pub expired_drafts: usize,
    pub orphan_sessions: usize,
}

pub(crate) async fn purge_session(
    server: &Gatehouse,
    session_id: SessionId,
) -> Result<usize, ServerError> {
    let prefix = format!("{session_id}-");
    let mut removed = 0usize;
    loop {
        let page = server
            .store
            .list_prefix(KIND_ATTACHMENTS, &prefix, None, STORE_BATCH_LIMIT as u64)
            .await?;
        if page.documents.is_empty() {
            break;
        }
        let batch: Vec<Change> = page
            .documents
            .into_iter()
            .map(|doc| Change {
                kind: KIND_ATTACHMENTS.into(),
                id: doc.id,
                expected_revision: Some(doc.revision),
                value: None,
            })
            .collect();
        removed += batch.len();
        server.store.apply(batch).await?;
    }
    if let Some(counter) = server
        .store
        .get(KIND_COUNTS, &session_id.to_string())
        .await?
    {
        server
            .store
            .apply(vec![Change {
                kind: KIND_COUNTS.into(),
                id: counter.id,
                expected_revision: Some(counter.revision),
                value: None,
            }])
            .await?;
    }
    if let Ok(store) = server.attachments() {
        store.remove_session_dir(session_id).await?;
    }
    Ok(removed)
}

pub(crate) async fn sweep(
    server: &Gatehouse,
    temp_ttl: Duration,
    draft_ttl: Duration,
) -> Result<SweepStats, ServerError> {
    let mut stats = SweepStats::default();
    let Ok(blob_store) = server.attachments() else {
        return Ok(stats);
    };
    stats.stale_temps = blob_store.sweep_stale_temps(temp_ttl)?;

    for session_id in blob_store.list_session_dirs()? {
        if server
            .store
            .get("sessions", &session_id.to_string())
            .await?
            .is_none()
        {
            purge_session(server, session_id).await?;
            stats.orphan_sessions += 1;
        }
    }

    let cutoff = now().saturating_sub(draft_ttl.as_secs());
    let mut cursor: Option<String> = None;
    loop {
        let page = server
            .store
            .list_page(KIND_ATTACHMENTS, cursor.as_deref(), 200)
            .await?;
        for doc in page.documents {
            let Ok(stored) = serde_json::from_value::<StoredAttachment>(doc.value) else {
                continue;
            };
            if stored.is_referenced || stored.attachment.created_at_unix_seconds > cutoff {
                continue;
            }
            let session_id = stored.attachment.session_id;
            let att_id = stored.attachment.attachment_id;
            let mut changes = vec![Change {
                kind: KIND_ATTACHMENTS.into(),
                id: doc.id,
                expected_revision: Some(doc.revision),
                value: None,
            }];
            if let Some(counter) = server
                .store
                .get(KIND_COUNTS, &session_id.to_string())
                .await?
                && let Ok(mut quota) = serde_json::from_value::<AttachmentQuota>(counter.value)
            {
                quota.count = quota.count.saturating_sub(1);
                quota.total_bytes = quota
                    .total_bytes
                    .saturating_sub(stored.attachment.byte_size);
                if let Ok(q) = change(
                    KIND_COUNTS,
                    &session_id.to_string(),
                    Some(counter.revision),
                    &quota,
                ) {
                    changes.push(q);
                }
            }
            if server.store.apply(changes).await.is_ok() {
                let _ = blob_store.remove_attachment(session_id, att_id).await;
                stats.expired_drafts += 1;
            }
        }
        if page.next.is_none() {
            break;
        }
        cursor = page.next;
    }
    Ok(stats)
}
