use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::SessionId;
use mochiba_extractors::Actor;
use mochiba_sessions::MessagePage;
use mochiba_sessions::SessionMessages;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Cursor {
    after: Option<u64>,
}

pub async fn messages(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(query): Query<Cursor>,
) -> Result<Json<MessagePage>, ServerError> {
    Ok(Json(
        server.session_messages(&actor, id, query.after).await?,
    ))
}
