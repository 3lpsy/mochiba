use gatehouse_store::{Change, Document, StoreError};
use gatehouse_wire::{ActorId, RequestId, SessionId, WebPushEventKind, WebPushPayload};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{
    Gatehouse, ServerError,
    service::{change, now},
};
use notifications::{
    DeliveryOutcome, WebPushService, WebPushSubscriptionRecord, sanitize_session_title,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const WEB_PUSH_TTL_SECS: u32 = 3600;
const MAX_WEB_PUSH_ATTEMPTS: u32 = 8;

#[derive(Serialize, Deserialize)]
pub(super) struct WebPushDelivery {
    pub(super) owner: ActorId,
    pub(super) subscription_id: RequestId,
    pub(super) event_type: WebPushEventKind,
    pub(super) session_id: SessionId,
    pub(super) sequence: u64,
    pub(super) attempts: u32,
    pub(super) retry_at: u64,
}

#[derive(Default, Deserialize)]
struct SessionTitleMetadata {
    #[serde(default)]
    title: String,
}

pub(super) async fn deliver_web_push(server: &Gatehouse, doc: Document) -> Result<(), ServerError> {
    let mut delivery: WebPushDelivery =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    let clock = now();
    if delivery.retry_at > clock {
        return Ok(());
    }
    // Optimistically claim this item so crashed workers release it after 30 seconds.
    delivery.retry_at = clock + 30;
    let claimed = server
        .store
        .apply(vec![change(
            "web_push_outbox",
            &doc.id,
            Some(doc.revision),
            &delivery,
        )?])
        .await?;
    let revision = claimed[0].revision.ok_or(ServerError::Unavailable)?;

    let outcome = match prepare_target(server, &delivery).await? {
        Some((service, sub_doc, mut subscription, title)) => {
            let payload = WebPushPayload {
                title: delivery.event_type.label().to_owned(),
                body: title,
                event_type: delivery.event_type,
                session_id: Some(delivery.session_id),
                url: format!("/sessions/{}", delivery.session_id),
            };
            let urgency = urgency_for(delivery.event_type);
            let permit = server
                .web_push_slots
                .acquire()
                .await
                .map_err(|_| ServerError::Unavailable)?;
            let result = service
                .send(&subscription, &payload, WEB_PUSH_TTL_SECS, urgency)
                .await;
            drop(permit);
            match result {
                DeliveryOutcome::Delivered => {
                    subscription.last_used_at = Some(now());
                    let _ = server
                        .save(
                            "web_push_subscriptions",
                            &sub_doc.id,
                            Some(sub_doc.revision),
                            &subscription,
                        )
                        .await;
                    DeliveryOutcome::Delivered
                }
                DeliveryOutcome::Expired => {
                    prune_expired_subscription(server, &sub_doc.id, sub_doc.revision).await;
                    DeliveryOutcome::Expired
                }
                other => other,
            }
        }
        None => DeliveryOutcome::PermanentFailure,
    };

    if outcome == DeliveryOutcome::TransientFailure {
        delivery.attempts += 1;
        if delivery.attempts < MAX_WEB_PUSH_ATTEMPTS {
            delivery.retry_at = now() + 5 * 2u64.pow(delivery.attempts);
            return server
                .save("web_push_outbox", &doc.id, Some(revision), &delivery)
                .await;
        }
        tracing::warn!(
            target: "gatehouse_server::notifications::web_push",
            event = %doc.id,
            "web push notification exhausted retries"
        );
    }

    // Always delete the claimed outbox entry on Delivered, Expired, PermanentFailure, or exhausted retries.
    server
        .store
        .apply(vec![Change {
            kind: "web_push_outbox".into(),
            id: doc.id,
            expected_revision: Some(revision),
            value: None,
        }])
        .await?;
    Ok(())
}

async fn prepare_target(
    server: &Gatehouse,
    delivery: &WebPushDelivery,
) -> Result<
    Option<(
        Arc<WebPushService>,
        Document,
        WebPushSubscriptionRecord,
        String,
    )>,
    ServerError,
> {
    let Some(service) = server.web_push.clone() else {
        return Ok(None);
    };
    let owner_id = delivery.owner.to_string();
    let Some(user_doc) = server.store.get("users", &owner_id).await? else {
        return Ok(None);
    };
    let user: mochiba_accounts::User =
        serde_json::from_value(user_doc.value).map_err(|_| ServerError::Unavailable)?;
    if !user.enabled {
        return Ok(None);
    }
    let session = match server
        .session(&user.principal, &delivery.session_id.to_string())
        .await
    {
        Ok(record) => record.value,
        Err(ServerError::NotFound | ServerError::Forbidden) => return Ok(None),
        Err(error) => return Err(error),
    };
    if !user
        .principal
        .is_profile_allowed(session.start.request.profile_id)
        || !user
            .principal
            .is_target_allowed(&session.start.request.execution)
    {
        return Ok(None);
    }
    let sub_key = format!("{}:{}", delivery.owner, delivery.subscription_id);
    let Some(sub_doc) = server.store.get("web_push_subscriptions", &sub_key).await? else {
        return Ok(None);
    };
    let subscription: WebPushSubscriptionRecord =
        serde_json::from_value(sub_doc.value.clone()).map_err(|_| ServerError::Unavailable)?;
    let title = session_title(server, delivery.session_id).await?;
    Ok(Some((service, sub_doc, subscription, title)))
}

async fn session_title(server: &Gatehouse, session_id: SessionId) -> Result<String, ServerError> {
    let raw = server
        .store
        .get("session_metadata", &session_id.to_string())
        .await?
        .and_then(|doc| serde_json::from_value::<SessionTitleMetadata>(doc.value).ok())
        .map(|meta| meta.title);
    Ok(sanitize_session_title(raw.as_deref()))
}

async fn prune_expired_subscription(server: &Gatehouse, sub_key: &str, expected_revision: u64) {
    // Separate best-effort delete so a concurrent rotation conflict never jams the outbox.
    match server
        .store
        .apply(vec![Change {
            kind: "web_push_subscriptions".into(),
            id: sub_key.to_owned(),
            expected_revision: Some(expected_revision),
            value: None,
        }])
        .await
    {
        Ok(_) | Err(StoreError::Conflict) => {}
        Err(error) => {
            tracing::warn!(
                target: "gatehouse_server::notifications::web_push",
                %error,
                "failed to prune expired web push subscription"
            );
        }
    }
}

const fn urgency_for(kind: WebPushEventKind) -> &'static str {
    match kind {
        WebPushEventKind::ApprovalRequested
        | WebPushEventKind::NetworkPrompt
        | WebPushEventKind::InputRequested
        | WebPushEventKind::TurnFailed
        | WebPushEventKind::SessionFailed => "high",
        WebPushEventKind::TurnCompleted | WebPushEventKind::Test => "normal",
    }
}
