use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_wire::ProfileId;
use mochiba_extractors::Actor;
use mochiba_sessions::{SessionDuplicate, SessionPolicy};
use mochiba_state::{Gatehouse, Profile, Revision, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn put_profile(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<Profile>>,
) -> Result<Json<Value>, ServerError> {
    if id != request.value.id.to_string() {
        return Err(ServerError::Invalid);
    }
    server
        .put_profile(&actor, request.expected_revision, request.value)
        .await?;
    profile_view(&server, &id).await
}

/// Administrator read of one profile as `{revision, value}`.
pub async fn profile(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<ProfileId>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    profile_view(&server, &id.to_string()).await
}

async fn profile_view(server: &Gatehouse, id: &str) -> Result<Json<Value>, ServerError> {
    let (document, value): (_, Profile) = server.document("profiles", id).await?;
    Ok(Json(json!({"revision":document.revision,"value":value})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicateProfile {
    name: String,
    expected_revision: u64,
}

pub async fn duplicate_profile(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<ProfileId>,
    Json(request): Json<DuplicateProfile>,
) -> Result<Json<ProfileId>, ServerError> {
    Ok(Json(
        server
            .duplicate_profile(&actor, id, request.expected_revision, request.name)
            .await?,
    ))
}
