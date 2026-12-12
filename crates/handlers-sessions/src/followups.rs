use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::{CommandId, FollowupRequest, QueuedFollowup, SessionId};
use mochiba_extractors::Actor;
use mochiba_followups::{FollowupQueue, FollowupRemoval};
use mochiba_state::{Gatehouse, ServerError};

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<Vec<QueuedFollowup>>, ServerError> {
    let id = server.followup_thread(&actor, id).await?.id;
    let page = server
        .store
        .list_prefix("followups", &format!("{id}-"), None, 32)
        .await?;
    Ok(Json(
        page.documents
            .into_iter()
            .map(|d| {
                serde_json::from_value::<mochiba_followups::Entry>(d.value)
                    .map(|entry| entry.item)
                    .map_err(|_| ServerError::Unavailable)
            })
            .collect::<Result<Vec<_>, _>>()?,
    ))
}

pub async fn add(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<FollowupRequest>,
) -> Result<Json<QueuedFollowup>, ServerError> {
    Ok(Json(server.enqueue_followup(&actor, id, request).await?))
}

pub async fn cancel(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, item)): Path<(SessionId, CommandId)>,
    Query(removal): Query<mochiba_followups::Removal>,
) -> Result<Json<bool>, ServerError> {
    server.remove_followup(&actor, id, item, removal).await?;
    Ok(Json(true))
}
