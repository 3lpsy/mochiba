use axum::{
    Json,
    extract::{Path, Query, State},
};
use mochiba_extractors::Actor;
use mochiba_session_commands::SessionCommands;
use mochiba_sessions::{SessionAdmission, SessionCommandDelivery, SessionEvents};
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn session(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(
        serde_json::to_value(server.session(&actor, &id).await?)
            .map_err(|_| ServerError::Unavailable)?,
    ))
}

#[derive(Deserialize)]
pub struct Cursor {
    #[serde(default)]
    after: u64,
}

pub async fn events(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(
        server.session_events(&actor, &id, cursor.after).await?
    )))
}

pub async fn command(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<gatehouse_wire::CommandEnvelope>,
) -> Result<Json<Value>, ServerError> {
    if request.session_id.to_string() != id {
        return Err(ServerError::Invalid);
    }
    if server
        .try_resolve_gatehouse_network_prompt(&actor, &request)
        .await?
    {
        return Ok(Json(json!({"accepted":true})));
    }
    server.command(&actor, request).await?;
    Ok(Json(json!({"accepted":true})))
}

pub async fn command_delivery(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((session, command)): Path<(gatehouse_wire::SessionId, gatehouse_wire::CommandId)>,
) -> Result<Json<gatehouse_wire::CommandDelivery>, ServerError> {
    Ok(Json(
        server.command_delivery(&actor, session, command).await?,
    ))
}
