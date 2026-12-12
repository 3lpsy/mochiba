use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_wire::{PromoteTrafficRuleRequest, SessionId};
use mochiba_extractors::Actor;
use mochiba_networking::NetworkPromote as _;
use mochiba_state::{Gatehouse, ServerError};
use serde_json::{Value, json};

pub async fn quick_rule(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(session_id): Path<SessionId>,
    Json(request): Json<PromoteTrafficRuleRequest>,
) -> Result<Json<Value>, ServerError> {
    server
        .apply_session_quick_rule(&actor, session_id, request)
        .await?;
    Ok(Json(json!({"applied": true})))
}
