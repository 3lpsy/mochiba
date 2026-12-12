//! Orchestrator `Stat` and version-verified `ReadChunk` helpers with immediate compaction.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionId,
};
use mochiba_filesystem::{FilesystemChunkCompaction as _, FilesystemRequests as _};
use mochiba_state::{Gatehouse, Principal, ServerError};
use orch_control::FilesystemOutcome;
use std::time::Duration;

const CHUNK_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn stat_file(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    path: &str,
) -> Result<gatehouse_wire::FilesystemEntry, ServerError> {
    let outcome = execute_fs(server, actor, session_id, path, FilesystemOperation::Stat).await?;
    match outcome {
        FilesystemOutcome::Success {
            response: FilesystemResponse::Stat { entry },
        } => Ok(entry),
        FilesystemOutcome::Failed {
            reason: orch_control::FilesystemFailure::Denied,
        } => Err(ServerError::Forbidden),
        FilesystemOutcome::Failed {
            reason: orch_control::FilesystemFailure::Conflict,
        } => Err(ServerError::Conflict),
        _ => Err(ServerError::NotFound),
    }
}

pub(super) async fn read_verified_chunk(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    path: &str,
    offset: u64,
    length: u32,
    expected_version: &str,
) -> Result<Vec<u8>, ServerError> {
    let request_id = RequestId::new();
    let request = FilesystemRequest {
        request_id,
        actor_id: actor.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: path.to_owned(),
        operation: FilesystemOperation::ReadChunk { offset, length },
    };
    let outcome = execute_request(server, actor, request).await?;
    let _ = server
        .forget_filesystem_chunk(&request_id.to_string())
        .await;
    match outcome {
        FilesystemOutcome::Success {
            response:
                FilesystemResponse::ReadChunk {
                    data_base64,
                    version,
                    ..
                },
        } => {
            if version != expected_version {
                return Err(ServerError::Conflict);
            }
            STANDARD
                .decode(data_base64)
                .map_err(|_| ServerError::Unavailable)
        }
        FilesystemOutcome::Failed {
            reason: orch_control::FilesystemFailure::Conflict,
        } => Err(ServerError::Conflict),
        FilesystemOutcome::Failed {
            reason: orch_control::FilesystemFailure::Denied,
        } => Err(ServerError::Forbidden),
        _ => Err(ServerError::Unavailable),
    }
}

async fn execute_fs(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    path: &str,
    operation: FilesystemOperation,
) -> Result<FilesystemOutcome, ServerError> {
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: actor.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: path.to_owned(),
        operation,
    };
    execute_request(server, actor, request).await
}

async fn execute_request(
    server: &Gatehouse,
    actor: &Principal,
    request: FilesystemRequest,
) -> Result<FilesystemOutcome, ServerError> {
    let session_str = request.session_id.to_string();
    let req_str = request.request_id.to_string();
    server.request_filesystem(actor, request).await?;
    let deadline = tokio::time::Instant::now() + CHUNK_TIMEOUT;
    loop {
        let notified = server.changed.notified();
        let current = server
            .filesystem_result(actor, &session_str, &req_str)
            .await?;
        if let Some(outcome) = current.outcome {
            return Ok(outcome);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(ServerError::Unavailable);
        }
        let _ =
            tokio::time::timeout((deadline - now).min(Duration::from_millis(500)), notified).await;
    }
}
