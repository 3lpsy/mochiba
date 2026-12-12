use axum::{
    Json,
    extract::{Path, State},
};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use serde_json::{Value, json};

pub async fn list_admin(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(kind): Path<String>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    if !["profiles", "machines", "sessions"].contains(&kind.as_str()) {
        return Err(ServerError::NotFound);
    }
    let documents = server.store.list(&kind, 1000).await?;
    Ok(Json(json!(
        documents
            .into_iter()
            .map(|d| json!({"id":d.id,"revision":d.revision,"value":d.value}))
            .collect::<Vec<_>>()
    )))
}
