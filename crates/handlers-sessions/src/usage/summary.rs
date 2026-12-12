use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::{AccountUsageObservation, HarnessEvent};
use mochiba_extractors::Actor;
use mochiba_providers::ProviderService;
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct SummaryQuery {
    ratecard: Option<String>,
}

pub async fn summary(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<Value>, ServerError> {
    let session = server.session(&actor, &id).await?;
    let card = if let Some(id) = query.ratecard {
        mochiba_state::service::ensure_name(&id)?;
        let (document, value): (_, orch_usage::RateCard) =
            server.document("ratecards", &id).await?;
        Some((document, value))
    } else {
        None
    };
    let prefix = format!("{id}-");
    let mut cursor = None;
    let mut accumulator = orch_usage::UsageAccumulator::default();
    let mut accounts = BTreeMap::<String, AccountUsageObservation>::new();
    let mut is_truncated = false;
    for index in 0..100 {
        let page = server
            .store
            .list_prefix("session_events", &prefix, cursor.as_deref(), 100)
            .await?;
        for document in page.documents {
            let event: gatehouse_wire::EventEnvelope =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if event.session_id != session.value.id {
                return Err(ServerError::Unavailable);
            }
            match event.event {
                HarnessEvent::UsageObserved { observation, .. } => accumulator
                    .observe(observation, card.as_ref().map(|(_, value)| value))
                    .map_err(|_| ServerError::Unavailable)?,
                HarnessEvent::AccountUsageObserved { observation } => {
                    merge_account(&mut accounts, observation);
                }
                _ => {}
            }
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
        is_truncated = index == 99;
    }
    let account = account_label(&server, &actor, &id).await?;
    let summary = accumulator
        .finish()
        .map_err(|_| ServerError::Unavailable)?
        .with_truncated(is_truncated);
    Ok(Json(json!({
        "coverage": summary.coverage,
        "has_observations": summary.has_observations,
        "summary": summary,
        "account_observations": accounts.into_values().collect::<Vec<_>>(),
        "account_label": account,
        "is_truncated": is_truncated,
        "ratecard": card.map(|(document, value)| json!({"id": document.id, "revision": document.revision, "value": value})),
        "provider_spend": null
    })))
}
fn merge_account(
    accounts: &mut BTreeMap<String, AccountUsageObservation>,
    observation: AccountUsageObservation,
) {
    if accounts
        .get(&observation.account_ref)
        .is_some_and(|prior| prior.observed_at_unix_ms > observation.observed_at_unix_ms)
    {
        return;
    }
    let prior = accounts
        .entry(observation.account_ref.clone())
        .or_insert_with(|| {
            let mut value = observation.clone();
            value.windows.clear();
            value
        });
    if prior.adapter_revision != observation.adapter_revision {
        prior.windows.clear();
    }
    prior.adapter_revision = observation.adapter_revision;
    prior.state = observation.state;
    prior.observed_at_unix_ms = observation.observed_at_unix_ms;
    for window in observation.windows {
        prior.windows.retain(|current| current.name != window.name);
        prior.windows.push(window);
    }
}

async fn account_label(
    server: &Gatehouse,
    actor: &mochiba_state::Principal,
    id: &str,
) -> Result<Option<String>, ServerError> {
    let Some(binding) = server.store.get("session_providers", id).await? else {
        return Ok(None);
    };
    let binding: mochiba_providers::SessionProvider =
        serde_json::from_value(binding.value).map_err(|_| ServerError::Unavailable)?;
    Ok(server
        .visible_provider_account(actor, &binding.account_id)
        .await
        .ok()
        .map(|account| account.value.label)
        .or(binding.account_label))
}
