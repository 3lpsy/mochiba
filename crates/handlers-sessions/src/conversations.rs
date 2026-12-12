use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_conversation::{ConfirmSwitch, Conversation, SwitchPreview, SwitchRequest};
use gatehouse_wire::SessionId;
use mochiba_conversations::{
    ConversationCoordinator, ConversationEnding, ConversationPreview, ConversationRecords,
    ConversationRecovery,
};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};

pub async fn conversation(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<Conversation>, ServerError> {
    Ok(Json(server.conversation(&actor, id).await?))
}

pub async fn preview(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<SwitchRequest>,
) -> Result<Json<SwitchPreview>, ServerError> {
    Ok(Json(server.preview_switch(&actor, id, &request).await?))
}

pub async fn switch(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<ConfirmSwitch>,
) -> Result<Json<Conversation>, ServerError> {
    Ok(Json(server.begin_switch(&actor, id, request).await?))
}

pub async fn recover(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<Conversation>, ServerError> {
    Ok(Json(server.recover_switch(&actor, id).await?))
}

pub async fn end(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let ending = server.end_session(&actor, id).await?;
    Ok(Json(
        serde_json::json!({"session_id":ending.session_id,"status":ending.status}),
    ))
}

pub async fn end_status(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let ending = server.session_ending(&actor, id).await?;
    Ok(Json(
        serde_json::json!({"session_id":ending.session_id,"status":ending.status}),
    ))
}
