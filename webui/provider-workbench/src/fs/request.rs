use std::fmt;

use gatehouse_webui_api::{Client, FilesystemFailure, FilesystemOutcome};
use gatehouse_wire::{
    ActorId, FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionId,
};

/// Typed runtime filesystem failure so callers can branch on optimistic conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsError {
    Conflict,
    Unsupported,
    Denied,
    TooLarge,
    Other(String),
}

impl FsError {
    /// Returns true when the error represents an optimistic concurrency or path conflict.
    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict)
    }

    pub(crate) fn from_failure(reason: FilesystemFailure) -> Self {
        match reason {
            FilesystemFailure::Conflict => Self::Conflict,
            FilesystemFailure::Unsupported => Self::Unsupported,
            FilesystemFailure::Denied => Self::Denied,
            FilesystemFailure::TooLarge => Self::TooLarge,
            _ => Self::Other(
                "The runtime could not complete this file operation. Try again when it reconnects."
                    .into(),
            ),
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => f.write_str(
                "The entry changed, already exists, or is a non-empty directory. Refresh and try again.",
            ),
            Self::Unsupported => {
                f.write_str("This runtime does not support this file operation.")
            }
            Self::Denied => f.write_str("You do not have permission for this file operation."),
            Self::TooLarge => {
                f.write_str("The file exceeds the supported workspace transfer limit.")
            }
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for FsError {}

/// Dispatches a runtime filesystem operation and returns a typed `FsError` on failure.
pub async fn request_typed(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    operation: FilesystemOperation,
) -> Result<FilesystemResponse, FsError> {
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: actor,
        session_id: session,
        root_id: "workspace".into(),
        path,
        operation,
    };
    execute_request_typed(client, &request).await
}

/// Dispatches a runtime filesystem operation and polls until completion.
pub async fn request(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    operation: FilesystemOperation,
) -> Result<FilesystemResponse, String> {
    request_typed(client, actor, session, path, operation)
        .await
        .map_err(|err| err.to_string())
}

const LONG_POLL_WAIT_MS: u64 = 2_000;
const BACKOFF_MS: [u32; 5] = [25, 50, 100, 250, 500];

/// Executes a prepared filesystem request and returns a typed `FsError` on failure.
pub async fn execute_request_typed(
    client: &Client,
    request: &FilesystemRequest,
) -> Result<FilesystemResponse, FsError> {
    let mut record = client
        .filesystem(request)
        .await
        .map_err(|e| FsError::Other(e.to_string()))?;
    for attempt in 0..120_usize {
        if let Some(outcome) = record.outcome {
            return match outcome {
                FilesystemOutcome::Success { response } => Ok(response),
                FilesystemOutcome::Failed { reason } => Err(FsError::from_failure(reason)),
            };
        }
        // Poll immediately on attempt 0 via server long-poll; back off progressively afterward.
        if attempt > 0 {
            let delay = BACKOFF_MS[(attempt - 1).min(BACKOFF_MS.len() - 1)];
            gloo_timers::future::TimeoutFuture::new(delay).await;
        }
        record = client
            .filesystem_result_wait(request.session_id, request.request_id, LONG_POLL_WAIT_MS)
            .await
            .map_err(|e| FsError::Other(e.to_string()))?;
    }
    Err(FsError::Other(
        "The runtime has not responded. Refresh to try again.".into(),
    ))
}

/// Executes a prepared filesystem request and polls until completion.
pub async fn execute_request(
    client: &Client,
    request: &FilesystemRequest,
) -> Result<FilesystemResponse, String> {
    execute_request_typed(client, request)
        .await
        .map_err(|err| err.to_string())
}
