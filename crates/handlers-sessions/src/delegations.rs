use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_conversation::{DelegateTask, DelegatedRun, DelegationPage};
use gatehouse_wire::{RequestId, SessionId};
use mochiba_delegations::{DelegationOutput, DelegationRecords};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};

#[derive(serde::Deserialize)]
pub struct Cursor {
    after: Option<RequestId>,
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<DelegationPage>, ServerError> {
    Ok(Json(server.delegated_runs(&actor, id, cursor.after).await?))
}

pub async fn start(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<DelegateTask>,
) -> Result<Json<DelegatedRun>, ServerError> {
    Ok(Json(server.delegate_task(&actor, id, request).await?))
}

#[derive(serde::Deserialize)]
pub struct OutputCursor {
    after: Option<u64>,
}

pub async fn output(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((source, run, child)): Path<(SessionId, RequestId, SessionId)>,
    Query(cursor): Query<OutputCursor>,
) -> Result<Json<gatehouse_conversation::ChildOutputPage>, ServerError> {
    Ok(Json(
        server
            .child_output(&actor, source, run, child, cursor.after.unwrap_or(0))
            .await?,
    ))
}
