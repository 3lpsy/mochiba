use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::{HarnessEvent, UsageObservation};
use mochiba_extractors::Actor;
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct UsageQuery {
    after: Option<String>,
}

pub async fn usage(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<UsageQuery>,
) -> Result<Json<Value>, ServerError> {
    let session = server.session(&actor, &id).await?;
    let prefix = format!("{id}-");
    if query
        .after
        .as_ref()
        .is_some_and(|cursor| !cursor.starts_with(&prefix))
    {
        return Err(ServerError::Invalid);
    }
    let page = server
        .store
        .list_prefix("session_events", &prefix, query.after.as_deref(), 100)
        .await?;
    let mut observations: Vec<UsageObservation> = Vec::new();
    let mut account_observations = Vec::new();
    for document in page.documents {
        let event: gatehouse_wire::EventEnvelope =
            serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
        match event.event {
            HarnessEvent::UsageObserved { observation, .. } => observations.push(observation),
            HarnessEvent::AccountUsageObserved { observation } => {
                account_observations.push(observation);
            }
            _ => {}
        }
    }
    let has_observations = !observations.is_empty();
    let coverage = if has_observations {
        "observations_only"
    } else {
        "unavailable"
    };
    Ok(Json(json!({
        "observations": observations,
        "account_observations": account_observations,
        "next": page.next,
        "session_status": session.value.status,
        "provider_spend": null,
        "has_observations": has_observations,
        "coverage": coverage
    })))
}
