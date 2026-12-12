use axum::{
    Json,
    extract::{Path, State},
};
use mochiba_extractors::Actor;
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Gatehouse, ServerError, streams::CatalogSignal};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Metadata {
    pub title: String,
    pub archived: bool,
    #[serde(default)]
    pub section: gatehouse_wire::ThreadSection,
    #[serde(default)]
    pub project: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    expected_revision: u64,
    title: String,
    archived: bool,
    section: Option<gatehouse_wire::ThreadSection>,
    project: Option<String>,
}

pub async fn update(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Update>,
) -> Result<Json<Value>, ServerError> {
    let session = server.session(&actor, &id).await?;
    if session.value.owner_id != actor.actor_id {
        return Err(ServerError::Forbidden);
    }
    if request.title.len() > 200 || request.title.chars().any(char::is_control) {
        return Err(ServerError::Invalid);
    }
    if request
        .project
        .as_deref()
        .is_some_and(|p| p.len() > 80 || p.chars().any(char::is_control))
    {
        return Err(ServerError::Invalid);
    }
    let current: Metadata = server
        .store
        .get("session_metadata", &id)
        .await?
        .map(|d| serde_json::from_value(d.value))
        .transpose()
        .map_err(|_| ServerError::Unavailable)?
        .unwrap_or_default();
    let metadata = Metadata {
        project: request
            .project
            .map_or(current.project, |p| p.trim().to_owned()),
        section: request.section.unwrap_or(current.section),
        title: request.title.trim().to_owned(),
        archived: request.archived,
    };
    let revision = request
        .expected_revision
        .checked_add(1)
        .ok_or(ServerError::Invalid)?;
    let expected = (request.expected_revision != 0).then_some(request.expected_revision);
    server
        .save("session_metadata", &id, expected, &metadata)
        .await?;
    server.streams.publish_catalog(
        session.value.owner_id,
        CatalogSignal::Upsert {
            session_id: session.value.id,
        },
    );
    Ok(Json(json!({"revision":revision,"value":metadata})))
}
