use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::{
    AgentSpawnedChildView, AgentToolAuditPage, AgentToolPolicy, AgentToolRpcRequest,
    AgentToolRpcResponse, AgentToolTokenRefreshResponse, CreateCrossSessionGrant,
    CrossSessionAccessGrant, CrossSessionGrantPage, SessionAgentToolOverride,
    SessionAgentToolsView, SessionId,
};
use mochiba_agent_tools::{AgentToolExecutor as _, AgentToolManagement as _};
use mochiba_agent_tools_store::{
    AgentToolAudit as _, AgentToolPolicyService as _, AgentToolTokens as _, CrossSessionGrants as _,
};
use mochiba_extractors::{Actor, AgentToolActor};
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct CursorQuery {
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<u64>,
}

pub async fn session_agent_tools(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<SessionAgentToolsView>, ServerError> {
    Ok(Json(server.session_agent_tools_view(&actor, id).await?))
}

pub async fn update_session_agent_tools(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(patch): Json<SessionAgentToolOverride>,
) -> Result<Json<AgentToolPolicy>, ServerError> {
    Ok(Json(
        server
            .put_session_agent_tool_override(&actor, id, patch)
            .await?,
    ))
}

pub async fn list_session_grants(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<Vec<CrossSessionAccessGrant>>, ServerError> {
    Ok(Json(server.list_session_grants(&actor, id).await?))
}

pub async fn create_session_grant(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<CreateCrossSessionGrant>,
) -> Result<Json<CrossSessionAccessGrant>, ServerError> {
    Ok(Json(
        server
            .create_cross_session_grant(&actor, id, request)
            .await?,
    ))
}

pub async fn revoke_session_grant(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, target)): Path<(SessionId, SessionId)>,
) -> Result<Json<Value>, ServerError> {
    server
        .revoke_cross_session_grant(&actor, id, target)
        .await?;
    Ok(Json(json!({"revoked": true})))
}

pub async fn session_children(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<Vec<AgentSpawnedChildView>>, ServerError> {
    Ok(Json(server.session_agent_tool_children(&actor, id).await?))
}

pub async fn session_audit(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(query): Query<CursorQuery>,
) -> Result<Json<AgentToolAuditPage>, ServerError> {
    Ok(Json(
        server
            .list_agent_tool_audit(&actor, id, query.after.as_deref(), query.limit)
            .await?,
    ))
}

pub async fn list_active_grants(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(query): Query<CursorQuery>,
) -> Result<Json<CrossSessionGrantPage>, ServerError> {
    Ok(Json(
        server
            .list_active_grants(&actor, query.after.as_deref())
            .await?,
    ))
}

pub async fn rpc(
    State(server): State<Gatehouse>,
    AgentToolActor(ctx): AgentToolActor,
    Json(request): Json<AgentToolRpcRequest>,
) -> Result<Json<AgentToolRpcResponse>, ServerError> {
    Ok(Json(server.execute_agent_tool_rpc(&ctx, request).await?))
}

pub async fn refresh_token(
    State(server): State<Gatehouse>,
    AgentToolActor(ctx): AgentToolActor,
) -> Result<Json<AgentToolTokenRefreshResponse>, ServerError> {
    Ok(Json(server.refresh_session_tool_token_bearer(&ctx).await?))
}
