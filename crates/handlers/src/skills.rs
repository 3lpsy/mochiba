use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use gatehouse_wire::{CachedSkill, SkillDefinition};
use mochiba_extractors::Actor;
use mochiba_skills::{SkillRemoval, SkillService};
use mochiba_state::{Gatehouse, Revision, ServerError, Versioned};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Cursor {
    after: Option<String>,
}

pub async fn list(
    State(server): State<Gatehouse>,
    _: Actor,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Value>, ServerError> {
    let page = server
        .store
        .list_page("skills", cursor.after.as_deref(), 100)
        .await?;
    Ok(Json(json!({"items": page.documents, "next": page.next})))
}

pub async fn get(
    State(server): State<Gatehouse>,
    _: Actor,
    Path(id): Path<String>,
) -> Result<Json<Versioned<CachedSkill>>, ServerError> {
    mochiba_state::service::ensure_name(&id)?;
    let (doc, value): (_, CachedSkill) = server.document("skills", &id).await?;
    Ok(Json(Versioned {
        revision: doc.revision,
        value,
    }))
}

pub async fn save(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<SkillDefinition>>,
) -> Result<Json<Value>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    let saved = server
        .put_skill(&actor, request.expected_revision, request.value)
        .await?;
    Ok(Json(json!({
        "applied": true,
        "revision": saved.revision,
        "skill": saved.value,
    })))
}

#[derive(Deserialize)]
pub struct Refresh {
    expected_revision: u64,
    #[serde(default)]
    approve_plugin_change: bool,
}

pub async fn refresh(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Refresh>,
) -> Result<Json<Value>, ServerError> {
    let updated = server
        .refetch_skill(
            &actor,
            &id,
            request.expected_revision,
            request.approve_plugin_change,
        )
        .await?;
    Ok(Json(json!({
        "refreshed": true,
        "revision": updated.revision,
        "skill": updated.value,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteQuery {
    expected_revision: u64,
}

pub async fn delete(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_skill(&actor, &id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
