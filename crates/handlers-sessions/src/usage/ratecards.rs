use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, Revision, ServerError, Versioned};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(untagged)]
pub enum RateCardWrite {
    Versioned(Revision<orch_usage::RateCard>),
    Legacy(orch_usage::RateCard),
}

pub async fn list(State(server): State<Gatehouse>, _: Actor) -> Result<Json<Value>, ServerError> {
    let page = server.store.list_page("ratecards", None, 1000).await?;
    if page.next.is_some() {
        return Err(ServerError::Unavailable);
    }
    Ok(Json(json!(page.documents)))
}

pub async fn save(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<RateCardWrite>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    ensure_card_id(&id)?;
    let (expected, card) = match request {
        RateCardWrite::Versioned(request) => (request.expected_revision, request.value),
        RateCardWrite::Legacy(card) => (None, card),
    };
    card.calculate(&gatehouse_wire::TokenCounts::default())
        .map_err(|_| ServerError::Invalid)?;
    let _guard = server.mutation.lock().await;
    let mut changes = vec![mochiba_state::service::change(
        "ratecards",
        &id,
        expected,
        &card,
    )?];
    if let Some(prior) = server.store.get("ratecards", &id).await? {
        if expected != Some(prior.revision) {
            return Err(ServerError::Conflict);
        }
        changes.push(mochiba_state::service::change(
            "ratecard_versions",
            &archive_key(&id, prior.revision),
            None,
            &prior.value,
        )?);
    }
    server.store.apply(changes).await?;
    let result = server
        .store
        .get("ratecards", &id)
        .await?
        .ok_or(ServerError::Unavailable)?;
    Ok(Json(json!(result)))
}

pub async fn get(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Versioned<orch_usage::RateCard>>, ServerError> {
    actor.ensure_admin()?;
    mochiba_state::service::ensure_name(&id)?;
    let (document, value) = server.document("ratecards", &id).await?;
    Ok(Json(Versioned {
        revision: document.revision,
        value,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteQuery {
    expected_revision: u64,
}

/// Usage reads name a card only per request, so nothing stored refers to one; the deleted head
/// is archived in `ratecard_versions` like every replaced revision.
pub async fn delete(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Result<StatusCode, ServerError> {
    actor.ensure_admin()?;
    mochiba_state::service::ensure_name(&id)?;
    let _guard = server.mutation.lock().await;
    let head = server
        .store
        .get("ratecards", &id)
        .await?
        .ok_or(ServerError::NotFound)?;
    if head.revision != query.expected_revision {
        return Err(ServerError::Conflict);
    }
    server
        .store
        .apply(vec![
            gatehouse_store::Change {
                kind: "ratecards".into(),
                id: id.clone(),
                expected_revision: Some(head.revision),
                value: None,
            },
            mochiba_state::service::change(
                "ratecard_versions",
                &archive_key(&id, head.revision),
                None,
                &head.value,
            )?,
        ])
        .await?;
    tracing::info!(target: "gatehouse_server::usage::ratecards", ratecard_id = id, actor_id = %actor.actor_id, "rate card deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// The archive key adds 21 bytes to the id, so ids stop short of the store's 128-byte limit.
const MAX_CARD_ID: usize = 128 - 21;

fn ensure_card_id(id: &str) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(id)?;
    if id.len() > MAX_CARD_ID {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

fn archive_key(id: &str, revision: u64) -> String {
    format!("{id}-{revision:020}")
}
