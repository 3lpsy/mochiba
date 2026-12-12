use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
};
use gatehouse_wire::{
    ActorId, NotificationDestinationInput, NotificationDestinationRecord, NotificationRule,
    NotificationSettings, NotificationTestResult,
};
use mochiba_extractors::Actor;
use mochiba_notification_delivery::{NotificationDestinations, ensure_full_account_scope};
use mochiba_state::{Gatehouse, Revision, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn read(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<NotificationSettings>, ServerError> {
    let owner = ensure_full_account_scope(&server, &actor).await?;
    Ok(Json(settings(&server, owner).await?))
}

pub async fn write(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<Revision<Vec<NotificationRule>>>,
) -> Result<Json<NotificationSettings>, ServerError> {
    let owner = ensure_full_account_scope(&server, &actor).await?;
    let current = settings(&server, owner).await?;
    if current.revision != request.expected_revision {
        return Err(ServerError::Conflict);
    }
    let mut seen = std::collections::BTreeSet::new();
    if request.value.len() > 8 {
        return Err(ServerError::Invalid);
    }
    for rule in &request.value {
        if !seen.insert(&rule.destination) {
            return Err(ServerError::Invalid);
        }
        if current.destinations.contains(&rule.destination) {
            server
                .validate_notification_rule_for_owner(owner, rule)
                .await?;
        } else if !current.rules.contains(rule) {
            return Err(ServerError::Invalid);
        }
    }
    server
        .save(
            "notification_rules",
            &owner.to_string(),
            request.expected_revision,
            &request.value,
        )
        .await?;
    Ok(Json(settings(&server, owner).await?))
}

// A rule subscribes to the whole account, including sessions outside a delegated token's scope.
pub(crate) async fn account_owner(
    server: &Gatehouse,
    actor: &mochiba_state::Principal,
) -> Result<ActorId, ServerError> {
    ensure_full_account_scope(server, actor).await
}

pub async fn list_destinations(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<NotificationDestinationRecord>>, ServerError> {
    Ok(Json(server.list_notification_destinations(&actor).await?))
}

pub async fn get_destination(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<NotificationDestinationRecord>, ServerError> {
    Ok(Json(
        server.get_notification_destination(&actor, &id).await?,
    ))
}

pub async fn put_destination(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<NotificationDestinationInput>>,
) -> Result<Json<NotificationDestinationRecord>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    Ok(Json(
        server
            .put_notification_destination(&actor, request.expected_revision, request.value)
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteRevisionQuery {
    expected_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRevisionBody {
    expected_revision: u64,
}

pub async fn delete_destination(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<DeleteRevisionQuery>,
    body: Bytes,
) -> Result<Json<Value>, ServerError> {
    let expected = if let Some(rev) = query.expected_revision {
        rev
    } else {
        serde_json::from_slice::<DeleteRevisionBody>(&body)
            .map_err(|_| ServerError::Invalid)?
            .expected_revision
    };
    server
        .delete_notification_destination(&actor, &id, expected)
        .await?;
    Ok(Json(json!({"deleted":true})))
}

pub async fn test_destination(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<NotificationTestResult>, ServerError> {
    Ok(Json(
        server.test_notification_destination(&actor, &id).await?,
    ))
}

async fn settings(server: &Gatehouse, owner: ActorId) -> Result<NotificationSettings, ServerError> {
    let destinations = server.available_notification_destinations(owner).await?;
    let value = server
        .store
        .get("notification_rules", &owner.to_string())
        .await?;
    let revision = value.as_ref().map(|d| d.revision);
    let rules = value
        .map(|d| serde_json::from_value(d.value))
        .transpose()
        .map_err(|_| ServerError::Unavailable)?
        .unwrap_or_default();
    Ok(NotificationSettings {
        revision,
        destinations,
        rules,
    })
}
