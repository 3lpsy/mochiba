use super::{
    store::StoredNotificationDestination,
    validate::{check_rate_limit, is_visible_to, synthetic_test_event},
};
use gatehouse_wire::{NotificationDestinationKind, NotificationRule, NotificationTestResult};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{ensure_name, now},
};
use notifications::DynamicSendParams;
use std::collections::BTreeSet;
use url::Url;

const TEST_RATE_LIMIT_PER_MINUTE: usize = 5;

pub(super) async fn send_test_destination(
    server: &Gatehouse,
    actor: &Principal,
    id: &str,
) -> Result<NotificationTestResult, ServerError> {
    ensure_name(id)?;
    {
        let mut map = server.notification_test_rate_limits.lock().await;
        let bucket = map.entry(actor.actor_id).or_default();
        if !check_rate_limit(bucket, now(), TEST_RATE_LIMIT_PER_MINUTE) {
            return Err(ServerError::RateLimited);
        }
    }
    if let Some(doc) = server.store.get("notification_destinations", id).await? {
        let dest: StoredNotificationDestination =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if !is_visible_to(&dest, actor) {
            return Err(ServerError::NotFound);
        }
        if !dest.enabled {
            return Err(ServerError::Conflict);
        }
        return deliver_dynamic_test(server, actor, &dest).await;
    }
    if let Some(static_notifs) = &server.notifications
        && static_notifs.is_available(actor.actor_id, id)
    {
        let (request, event) = synthetic_test_event(NotificationDestinationKind::Webhook);
        let rule = NotificationRule {
            destination: id.to_owned(),
            events: BTreeSet::from([event.event]),
            request,
        };
        return match static_notifs.send(actor.actor_id, &rule, event).await {
            Ok(()) => Ok(NotificationTestResult {
                delivered: true,
                status_code: Some(200),
                error: None,
            }),
            Err(_) => Ok(NotificationTestResult {
                delivered: false,
                status_code: None,
                error: Some("Delivery failed".into()),
            }),
        };
    }
    Err(ServerError::NotFound)
}

async fn deliver_dynamic_test(
    server: &Gatehouse,
    actor: &Principal,
    dest: &StoredNotificationDestination,
) -> Result<NotificationTestResult, ServerError> {
    let secret = match dest.credential_id.as_deref() {
        Some(cred_id) => Some(
            server
                .vault()?
                .resolve_notification(
                    Some(gatehouse_vault::Access {
                        actor_id: actor.actor_id,
                        is_admin: actor.is_admin,
                    }),
                    cred_id,
                    &dest.id,
                    dest.is_shared_credential_scope(),
                )
                .await?,
        ),
        None => None,
    };
    let url = Url::parse(&dest.url).map_err(|_| ServerError::Invalid)?;
    let (request, event) = synthetic_test_event(dest.kind);
    let key = format!("test-{}", event.session_id);
    match notifications::send_dynamic(
        &server.notification_http_policy,
        DynamicSendParams {
            url: &url,
            kind: dest.kind,
            auth_mode: &dest.auth_mode,
            secret: secret.as_deref().map(String::as_str),
            default_headers: &dest.default_headers,
            rule_request: &request,
            event,
            idempotency_key: &key,
        },
    )
    .await
    {
        Ok(res) => Ok(NotificationTestResult {
            delivered: res.delivered,
            status_code: Some(res.status_code),
            error: (!res.delivered).then(|| format!("Endpoint returned HTTP {}", res.status_code)),
        }),
        Err(_) => Ok(NotificationTestResult {
            delivered: false,
            status_code: None,
            error: Some("Delivery failed".into()),
        }),
    }
}
