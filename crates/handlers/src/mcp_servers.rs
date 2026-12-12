use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_wire::ExternalMcpServer;
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, McpServerCatalog as _, Revision, ServerError, Versioned};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteRequest {
    expected_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveRequest {
    expected_revision: u64,
    approved: bool,
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<Versioned<ExternalMcpServer>>>, ServerError> {
    Ok(Json(server.list_mcp_servers(&actor).await?))
}

pub async fn get(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Versioned<ExternalMcpServer>>, ServerError> {
    Ok(Json(server.get_mcp_server(&actor, &id).await?))
}

pub async fn put(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<ExternalMcpServer>>,
) -> Result<Json<Versioned<ExternalMcpServer>>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    Ok(Json(
        server
            .put_mcp_server(&actor, request.expected_revision, request.value)
            .await?,
    ))
}

pub async fn approve(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<ApproveRequest>,
) -> Result<Json<Versioned<ExternalMcpServer>>, ServerError> {
    Ok(Json(
        server
            .approve_mcp_server(&actor, &id, request.expected_revision, request.approved)
            .await?,
    ))
}

pub async fn delete(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<DeleteRequest>,
) -> Result<Json<Value>, ServerError> {
    server
        .delete_mcp_server(&actor, &id, request.expected_revision)
        .await?;
    Ok(Json(json!({"deleted": true})))
}
