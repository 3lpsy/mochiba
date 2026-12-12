use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_goal::{GoalControl, StartGoal, ThreadGoal};
use gatehouse_wire::SessionId;
use mochiba_extractors::Actor;
use mochiba_goals::GoalRecords;
use mochiba_state::{Gatehouse, ServerError};

pub async fn read(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<Option<ThreadGoal>>, ServerError> {
    Ok(Json(server.thread_goal(&actor, id).await?))
}

pub async fn start(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<StartGoal>,
) -> Result<Json<ThreadGoal>, ServerError> {
    Ok(Json(server.start_goal(&actor, id, request).await?))
}

pub async fn control(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Json(request): Json<GoalControl>,
) -> Result<Json<ThreadGoal>, ServerError> {
    Ok(Json(server.control_goal(&actor, id, request).await?))
}
