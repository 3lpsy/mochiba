use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use gatehouse_wire::{FilesystemOperation, FilesystemRequest, FilesystemResponse, SessionId};
use mochiba_extractors::Actor;
use mochiba_filesystem::{FilesystemChunkCompaction as _, FilesystemRecord, FilesystemRequests};
use mochiba_state::{Gatehouse, ServerError};
use orch_control::FilesystemOutcome;
use serde::Deserialize;
use std::time::Duration;

const MAX_WAIT_MS: u64 = 2_000;

#[derive(Deserialize, Default)]
pub struct ResultQuery {
    #[serde(default)]
    pub wait_ms: Option<u64>,
}

#[derive(Deserialize)]
pub struct ContentQuery {
    pub path: String,
    #[serde(default)]
    pub download: Option<u8>,
}

fn is_internal_only_operation(operation: &FilesystemOperation) -> bool {
    matches!(
        operation,
        FilesystemOperation::RestoreWorkspace { .. }
            | FilesystemOperation::RestoreWorkspaceArchive { .. }
            | FilesystemOperation::Git {
                operation: gatehouse_wire::GitOperation::Export { .. }
            }
            | FilesystemOperation::StageAttachment { .. }
    )
}

pub async fn submit(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<FilesystemRequest>,
) -> Result<Json<FilesystemRecord>, ServerError> {
    if is_internal_only_operation(&request.operation) {
        return Err(ServerError::Forbidden);
    }
    if request.session_id.to_string() != id {
        return Err(ServerError::Invalid);
    }
    Ok(Json(server.request_filesystem(&actor, request).await?))
}

pub async fn result(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, request)): Path<(String, String)>,
    Query(query): Query<ResultQuery>,
) -> Result<Json<FilesystemRecord>, ServerError> {
    let wait_ms = query.wait_ms.unwrap_or(0).min(MAX_WAIT_MS);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    let record = loop {
        let notified = server.changed.notified();
        let record = server.filesystem_result(&actor, &id, &request).await?;
        if is_internal_only_operation(&record.request.operation) {
            return Err(ServerError::Forbidden);
        }
        if record.outcome.is_some() || wait_ms == 0 {
            break record;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break record;
        }
        let _ = tokio::time::timeout(deadline - now, notified).await;
    };

    // Compact ReadChunk payload immediately after it is delivered to the caller.
    if matches!(
        record.outcome,
        Some(FilesystemOutcome::Success {
            response: FilesystemResponse::ReadChunk { .. }
        })
    ) {
        let _ = server.forget_filesystem_chunk(&request).await;
    }
    Ok(Json(record))
}

pub async fn content(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(query): Query<ContentQuery>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    crate::filesystem_content::stream_content(server, actor, id, query, headers).await
}
