use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
};
use gatehouse_wire::{
    ForgeSubmission, GitConnectionInput, GitConnectionRecord, PublishRepositoryRequest,
    PublishRepositoryResponse, PullRequests, PullReview, SessionId,
};
use mochiba_extractors::Actor;
use mochiba_source_control::{
    GitAccess, GitConnectionsService, GitPublish, GitReceipts, forge_error,
};
use mochiba_state::{Gatehouse, Revision, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Page {
    page: Option<u32>,
}

pub async fn pulls(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(q): Query<Page>,
) -> Result<Json<PullRequests>, ServerError> {
    let page = q.page.unwrap_or(1);
    if page == 0 || page > 100_000 {
        return Err(ServerError::Invalid);
    }
    let result = if let Some(c) = server.forge_connection(&actor, id, false).await? {
        c.pulls(page).await.map_err(|error| forge_error(&error))?
    } else {
        PullRequests {
            items: vec![],
            next: None,
            permissions: std::collections::BTreeSet::new(),
        }
    };
    Ok(Json(result))
}

#[derive(Deserialize)]
pub struct ReviewQuery {
    path: Option<String>,
    page: Option<u32>,
    head: String,
}

pub async fn review(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, number)): Path<(SessionId, u64)>,
    Query(q): Query<ReviewQuery>,
) -> Result<Json<PullReview>, ServerError> {
    let connection = server
        .forge_connection(&actor, id, false)
        .await?
        .ok_or(ServerError::Forbidden)?;
    Ok(Json(
        connection
            .review(number, &q.head, q.page.unwrap_or(1), q.path.as_deref())
            .await
            .map_err(|error| forge_error(&error))?,
    ))
}

pub async fn submit(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<ForgeSubmission>,
) -> Result<Json<()>, ServerError> {
    server.submit_forge(&actor, id, &request).await?;
    Ok(Json(()))
}

pub async fn summary(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, number)): Path<(SessionId, u64)>,
) -> Result<Json<gatehouse_wire::PullRequest>, ServerError> {
    let connection = server
        .forge_connection(&actor, id, false)
        .await?
        .ok_or(ServerError::NotFound)?;
    Ok(Json(
        connection
            .lookup(number)
            .await
            .map_err(|error| forge_error(&error))?,
    ))
}

pub async fn publish(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<PublishRepositoryRequest>,
) -> Result<Json<PublishRepositoryResponse>, ServerError> {
    Ok(Json(
        server
            .publish_local_repository(&actor, id, &request)
            .await?,
    ))
}

pub async fn list_connections(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<GitConnectionRecord>>, ServerError> {
    Ok(Json(server.list_git_connections(&actor).await?))
}

pub async fn get_connection(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<GitConnectionRecord>, ServerError> {
    Ok(Json(server.get_git_connection(&actor, &id).await?))
}

pub async fn put_connection(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<GitConnectionInput>>,
) -> Result<Json<GitConnectionRecord>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    Ok(Json(
        server
            .put_git_connection(&actor, request.expected_revision, request.value)
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteRevisionQuery {
    expected_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRevisionBody {
    expected_revision: u64,
}

pub async fn delete_connection(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<DeleteRevisionQuery>,
    body: Bytes,
) -> Result<Json<Value>, ServerError> {
    let expected = resolve_expected_revision(query.expected_revision, &body)?;
    server.delete_git_connection(&actor, &id, expected).await?;
    Ok(Json(json!({"deleted":true})))
}

fn resolve_expected_revision(query: Option<u64>, body: &[u8]) -> Result<u64, ServerError> {
    if let Some(rev) = query {
        return Ok(rev);
    }
    let parsed: DeleteRevisionBody =
        serde_json::from_slice(body).map_err(|_| ServerError::Invalid)?;
    Ok(parsed.expected_revision)
}
