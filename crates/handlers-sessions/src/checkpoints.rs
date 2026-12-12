use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_conversation::{CheckpointPage, RestoreCheckpoint, RestoredHistory, TurnCheckpoint};
use gatehouse_wire::SessionId;
use mochiba_conversations::{
    ConversationCheckpointsFork, ConversationCheckpointsHistory, ConversationCheckpointsRecords,
    ConversationCheckpointsRestore, ConversationCheckpointsRevert,
};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Cursor {
    after: Option<u64>,
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(query): Query<Cursor>,
) -> Result<Json<CheckpointPage>, ServerError> {
    Ok(Json(
        server.turn_checkpoints(&actor, id, query.after).await?,
    ))
}

pub async fn restore(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, sequence)): Path<(SessionId, u64)>,
    Json(request): Json<RestoreCheckpoint>,
) -> Result<Json<TurnCheckpoint>, ServerError> {
    Ok(Json(
        server
            .restore_checkpoint(&actor, id, sequence, request)
            .await?,
    ))
}

pub async fn history(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(query): Query<Cursor>,
) -> Result<Json<Option<RestoredHistory>>, ServerError> {
    Ok(Json(
        server
            .restored_history(&actor, id, query.after.unwrap_or(0))
            .await?,
    ))
}

pub async fn fork(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, sequence)): Path<(SessionId, u64)>,
    Json(request): Json<gatehouse_conversation::ForkCheckpoint>,
) -> Result<Json<TurnCheckpoint>, ServerError> {
    Ok(Json(
        server
            .fork_checkpoint(&actor, id, sequence, &request)
            .await?,
    ))
}

pub async fn revert(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, sequence)): Path<(SessionId, u64)>,
    Json(request): Json<gatehouse_conversation::RevertThread>,
) -> Result<Json<gatehouse_conversation::Conversation>, ServerError> {
    Ok(Json(
        server.revert_thread(&actor, id, sequence, &request).await?,
    ))
}
