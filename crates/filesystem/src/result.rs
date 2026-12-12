use super::FilesystemRecord;
use crate::forget::{KIND_READ_RECEIPTS, KIND_WRITE_RECEIPTS};
use gatehouse_wire::{FilesystemOperation, RequestId};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord,
    service::{change, digest, now},
};
use orch_control::{FilesystemOutcome, ServerMessage};
use std::future::Future;

pub trait FilesystemResult {
    fn accept_filesystem_result(
        &self,
        id: &str,
        connection: RequestId,
        sequence: u64,
        request_id: RequestId,
        outcome: FilesystemOutcome,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl FilesystemResult for Gatehouse {
    async fn accept_filesystem_result(
        &self,
        id: &str,
        connection: RequestId,
        sequence: u64,
        request_id: RequestId,
        outcome: FilesystemOutcome,
    ) -> Result<(), ServerError> {
        outcome.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (doc, mut machine): (_, Machine) = self.document("machines", id).await?;
        self.ensure_connection(&machine, connection).await?;
        let request_key = request_id.to_string();
        let (record_doc, mut record): (_, FilesystemRecord) =
            self.document("filesystem_requests", &request_key).await?;
        outcome
            .ensure_matches(&record.request)
            .map_err(|_| ServerError::Invalid)?;
        if record.machine_id != id
            || record.sequence != sequence
            || record.runtime_epoch != machine.runtime_epoch
        {
            return Err(ServerError::Forbidden);
        }
        let (_, session): (_, SessionRecord) = self
            .document("sessions", &record.request.session_id.to_string())
            .await?;
        if session.machine_id != id {
            return Err(ServerError::Forbidden);
        }
        if sequence <= machine.acknowledged_assignment {
            let receipt_kind = if matches!(
                record.request.operation,
                FilesystemOperation::Git {
                    operation: gatehouse_wire::GitOperation::Export { .. }
                }
            ) {
                Some("git_chunk_receipts")
            } else if matches!(
                record.request.operation,
                FilesystemOperation::ReadChunk { .. }
            ) {
                Some(KIND_READ_RECEIPTS)
            } else {
                None
            };
            if let Some(kind) = receipt_kind
                && let Some(receipt) = self.store.get(kind, &request_key).await?
            {
                let hash = digest(&serde_json::to_vec(&outcome).map_err(|_| ServerError::Invalid)?);
                return if receipt.value.as_str() == Some(&hash) {
                    Ok(())
                } else {
                    Err(ServerError::Conflict)
                };
            }
            return if record.outcome.as_ref() == Some(&outcome) {
                Ok(())
            } else {
                Err(ServerError::Conflict)
            };
        }
        if machine.acknowledged_assignment.checked_add(1) != Some(sequence) {
            return Err(ServerError::Conflict);
        }
        let assign_key = format!("{id}-{sequence:020}");
        let (assign_doc, mut assignment): (_, ServerMessage) =
            self.document("assignments", &assign_key).await?;
        if !matches!(&assignment, ServerMessage::Filesystem { request, .. } if *request == record.request)
        {
            return Err(ServerError::Conflict);
        }
        machine.acknowledged_assignment = sequence;
        record.outcome = Some(outcome);
        record.completed_at_unix_seconds = Some(now());

        let mut changes = vec![change("machines", id, Some(doc.revision), &machine)?];
        compact_write_chunk(
            self,
            &request_key,
            &assign_key,
            assign_doc.revision,
            &mut record,
            &mut assignment,
            &mut changes,
        )
        .await?;
        changes.push(change(
            "filesystem_requests",
            &request_key,
            Some(record_doc.revision),
            &record,
        )?);
        self.store.apply(changes).await?;
        self.changed.notify_waiters();
        Ok(())
    }
}

async fn compact_write_chunk(
    server: &Gatehouse,
    request_key: &str,
    assign_key: &str,
    assign_revision: u64,
    record: &mut FilesystemRecord,
    assignment: &mut ServerMessage,
    changes: &mut Vec<gatehouse_store::Change>,
) -> Result<(), ServerError> {
    if !matches!(
        record.request.operation,
        FilesystemOperation::WriteChunk { .. }
    ) {
        return Ok(());
    }
    let request_hash =
        digest(&serde_json::to_vec(&record.request).map_err(|_| ServerError::Invalid)?);
    if let FilesystemOperation::WriteChunk { data_base64, .. } = &mut record.request.operation {
        data_base64.clear();
    }
    if let ServerMessage::Filesystem { request, .. } = assignment
        && let FilesystemOperation::WriteChunk { data_base64, .. } = &mut request.operation
    {
        data_base64.clear();
    }
    changes.push(change(
        "assignments",
        assign_key,
        Some(assign_revision),
        assignment,
    )?);
    if server
        .store
        .get(KIND_WRITE_RECEIPTS, request_key)
        .await?
        .is_none()
    {
        changes.push(change(
            KIND_WRITE_RECEIPTS,
            request_key,
            None,
            &request_hash,
        )?);
    }
    Ok(())
}
