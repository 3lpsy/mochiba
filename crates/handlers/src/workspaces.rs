use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use gatehouse_workspace::{CloneWorkspaceRequest, PromoteWorkspace, Workspace};
use mochiba_extractors::Actor;
use mochiba_sessions::SessionWorkspace;
use mochiba_state::{Gatehouse, Revision, ServerError, Versioned};
use mochiba_workspaces::{
    WorkspaceArtifactsSupport, WorkspaceClone, WorkspacePlacementService, WorkspaceRemoval,
    WorkspaceService, WorkspaceWorktrees,
};

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<Versioned<Workspace>>>, ServerError> {
    Ok(Json(server.workspaces(&actor).await?))
}

pub async fn get_one(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Versioned<Workspace>>, ServerError> {
    Ok(Json(server.workspace(&actor, &id).await?))
}

pub async fn put(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<Workspace>>,
) -> Result<Json<Versioned<Workspace>>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    server
        .put_workspace(&actor, request.expected_revision, request.value)
        .await?;
    Ok(Json(server.workspace(&actor, &id).await?))
}

pub async fn delete(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<crate::removal::ExpectedRevision>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_workspace(&actor, &id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn promote(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<PromoteWorkspace>,
) -> Result<Json<Versioned<Workspace>>, ServerError> {
    Ok(Json(server.promote_workspace(&actor, &id, request).await?))
}

pub async fn start(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<mochiba_workspaces::StartWorkspaceRequest>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let session_id = request.envelope.request.session_id;
    server.start_workspace(&actor, &id, request).await?;
    Ok(Json(
        serde_json::json!({"accepted":true,"session_id":session_id}),
    ))
}

pub async fn session_workspace(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Option<Versioned<Workspace>>>, ServerError> {
    Ok(Json(server.session_workspace(&actor, &id).await?))
}

pub async fn placement(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Option<gatehouse_workspace::WorkspacePlacement>>, ServerError> {
    Ok(Json(
        server.prepared_workspace_placement(&actor, &id).await?,
    ))
}

pub async fn create(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<gatehouse_workspace::CreateWorktree>,
) -> Result<Json<Workspace>, ServerError> {
    server.create_worktree(&actor, &id, request).await.map(Json)
}

pub async fn support(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<mochiba_workspaces::GitSupport>, ServerError> {
    Ok(Json(server.workspace_git_support(&actor, &id).await?))
}

pub async fn clone_workspace(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<CloneWorkspaceRequest>,
) -> Result<Json<Versioned<Workspace>>, ServerError> {
    Ok(Json(server.clone_workspace(&actor, request).await?))
}
