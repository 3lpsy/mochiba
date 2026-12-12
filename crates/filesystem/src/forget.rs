use super::FilesystemRecord;
use gatehouse_wire::{FilesystemOperation, FilesystemResponse};
use mochiba_state::{
    Gatehouse, ServerError,
    service::{change, digest, now},
};
use orch_control::{FilesystemFailure, FilesystemOutcome};
use std::future::Future;
use std::time::Duration;

pub(crate) const KIND_WRITE_RECEIPTS: &str = "filesystem_chunk_receipts";
pub(crate) const KIND_READ_RECEIPTS: &str = "filesystem_read_receipts";

pub trait FilesystemChunkCompaction {
    /// Strip a consumed `ReadChunk` payload from durable state while keeping an outcome receipt hash.
    fn forget_filesystem_chunk(
        &self,
        request_id: &str,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    /// Compact unpolled `ReadChunk` records whose completion age exceeds `max_age`.
    fn sweep_abandoned_read_chunks(
        &self,
        max_age: Duration,
    ) -> impl Future<Output = Result<usize, ServerError>> + Send;
}

impl FilesystemChunkCompaction for Gatehouse {
    async fn forget_filesystem_chunk(&self, request_id: &str) -> Result<(), ServerError> {
        let _guard = self.mutation.lock().await;
        compact_read_chunk_locked(self, request_id).await
    }

    async fn sweep_abandoned_read_chunks(&self, max_age: Duration) -> Result<usize, ServerError> {
        let cutoff = now().saturating_sub(max_age.as_secs());
        let mut compacted = 0usize;
        let mut cursor: Option<String> = None;
        loop {
            let page = self
                .store
                .list_page("filesystem_requests", cursor.as_deref(), 200)
                .await?;
            for doc in page.documents {
                let Ok(record) = serde_json::from_value::<FilesystemRecord>(doc.value) else {
                    continue;
                };
                if !matches!(
                    record.request.operation,
                    FilesystemOperation::ReadChunk { .. }
                ) {
                    continue;
                }
                let is_completed_read = matches!(
                    record.outcome,
                    Some(FilesystemOutcome::Success {
                        response: FilesystemResponse::ReadChunk { .. }
                    })
                );
                if is_completed_read
                    && record
                        .completed_at_unix_seconds
                        .is_some_and(|ts| ts <= cutoff)
                    && self.forget_filesystem_chunk(&doc.id).await.is_ok()
                {
                    compacted += 1;
                }
            }
            if page.next.is_none() {
                break;
            }
            cursor = page.next;
        }
        Ok(compacted)
    }
}

async fn compact_read_chunk_locked(
    server: &Gatehouse,
    request_id: &str,
) -> Result<(), ServerError> {
    let Some(doc) = server.store.get("filesystem_requests", request_id).await? else {
        return Ok(());
    };
    let mut record: FilesystemRecord =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    if !matches!(
        record.request.operation,
        FilesystemOperation::ReadChunk { .. }
    ) {
        return Ok(());
    }
    if !matches!(
        record.outcome,
        Some(FilesystemOutcome::Success {
            response: FilesystemResponse::ReadChunk { .. }
        })
    ) {
        return Ok(());
    }
    let response = record.outcome.take().ok_or(ServerError::Conflict)?;
    let hash = digest(&serde_json::to_vec(&response).map_err(|_| ServerError::Unavailable)?);
    record.outcome = Some(FilesystemOutcome::Failed {
        reason: FilesystemFailure::Expired,
    });
    let mut changes = vec![change(
        "filesystem_requests",
        request_id,
        Some(doc.revision),
        &record,
    )?];
    if server
        .store
        .get(KIND_READ_RECEIPTS, request_id)
        .await?
        .is_none()
    {
        changes.push(change(KIND_READ_RECEIPTS, request_id, None, &hash)?);
    }
    server.store.apply(changes).await?;
    Ok(())
}
