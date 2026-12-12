use super::{model::ControlLoop, state::ReplayState};
use crate::{ClientMessage, ControlError, FilesystemFailure, FilesystemOutcome};
use gatehouse_trace_context::{Operation, Unit};
use gatehouse_wire::FilesystemRequest;
impl ControlLoop {
    pub(super) async fn dispatch_filesystem(
        &self,
        sequence: u64,
        fingerprint: [u8; 32],
        request: FilesystemRequest,
        is_expired: bool,
        state: &mut ReplayState,
    ) -> Result<ClientMessage, ControlError> {
        let request_id = request.request_id;
        let is_mutation = request.operation.is_mutation();
        let outcome = if is_expired {
            FilesystemOutcome::Failed {
                reason: FilesystemFailure::Expired,
            }
        } else {
            let session_id = request.session_id.to_string();
            let served = Unit::new(Operation::SessionFilesystem)
                .with_session(&session_id)
                .with_action(request.operation.kind())
                .run_result(async {
                    self.manager
                        .filesystem(request)
                        .await
                        .map_err(|error| failure(&error, is_mutation))
                })
                .await;
            match served {
                Ok(response) => FilesystemOutcome::Success { response },
                Err(reason) => FilesystemOutcome::Failed { reason },
            }
        };
        let outcome = if outcome.ensure_valid().is_ok() {
            outcome
        } else {
            FilesystemOutcome::Failed {
                reason: FilesystemFailure::TooLarge,
            }
        };
        if let FilesystemOutcome::Failed { reason } = &outcome {
            tracing::warn!(%request_id, ?reason, "filesystem request failed");
        }
        state.assignments = sequence;
        state
            .receipts
            .insert(sequence, (fingerprint, outcome.is_success()));
        let result = ClientMessage::FilesystemResult {
            sequence,
            request_id,
            outcome,
        };
        state.filesystem_receipts.insert(sequence, result.clone());
        while state.receipts.len() > 256
            || serde_json::to_vec(&state.filesystem_receipts)
                .map_err(|_| ControlError::Invalid)?
                .len()
                > crate::filesystem::MAX_FILESYSTEM_RECEIPT_BYTES
        {
            let (old, _) = state
                .receipts
                .pop_first()
                .ok_or(ControlError::Backpressure)?;
            state.filesystem_receipts.remove(&old);
        }
        state.intent = None;
        state.persist()?;
        Ok(result)
    }
}

/// The reason a failed request reports; its fixed name is all the unit's closing line says.
fn failure(error: &orch_core::CoreError, is_mutation: bool) -> FilesystemFailure {
    use orch_core::CoreError;
    use orch_filesystem::FilesystemError;
    match error {
        CoreError::Filesystem(FilesystemError::Unsupported) => FilesystemFailure::Unsupported,
        CoreError::Filesystem(FilesystemError::Conflict) => FilesystemFailure::Conflict,
        CoreError::Unauthorized(_) | CoreError::Filesystem(FilesystemError::Unauthorized) => {
            FilesystemFailure::Denied
        }
        _ if is_mutation => FilesystemFailure::Indeterminate,
        _ => FilesystemFailure::Unavailable,
    }
}
