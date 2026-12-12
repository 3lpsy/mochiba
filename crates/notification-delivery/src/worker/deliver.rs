use crate::destinations::{StoredNotificationDestination, get_usable_dynamic_destination};
use gatehouse_store::{Change, Document};
use gatehouse_wire::{ActorId, NotificationRule, SessionNotification};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{change, now},
};
use notifications::DynamicSendParams;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Serialize, Deserialize)]
pub(super) struct Delivery {
    pub owner: ActorId,
    pub event: SessionNotification,
    pub destination: String,
    pub revision: u64,
    pub attempts: u32,
    pub retry_at: u64,
}

pub(super) enum ResolvedTarget {
    Dynamic(Box<StoredNotificationDestination>),
    Static,
}

pub(super) async fn deliver_notification(
    server: &Gatehouse,
    doc: Document,
) -> Result<(), ServerError> {
    let mut delivery: Delivery =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    let clock = now();
    if delivery.retry_at > clock {
        return Ok(());
    }
    // A crashed sender releases the claim when retry_at passes. Receivers also get a stable idempotency key.
    delivery.retry_at = clock + 30;
    let claimed = server
        .store
        .apply(vec![change(
            "notification_outbox",
            &doc.id,
            Some(doc.revision),
            &delivery,
        )?])
        .await?;
    let revision = claimed[0].revision.ok_or(ServerError::Unavailable)?;
    if let Some((rule, target, principal)) = current_notification_rule(server, &delivery).await? {
        let failed = match target {
            ResolvedTarget::Dynamic(dest) => {
                deliver_dynamic(server, &dest, &principal, &rule, delivery.event).await
            }
            ResolvedTarget::Static => match &server.notifications {
                Some(client) => client
                    .send(delivery.owner, &rule, delivery.event)
                    .await
                    .is_err(),
                None => false,
            },
        };
        if failed {
            delivery.attempts += 1;
            if delivery.attempts < 8 {
                delivery.retry_at = now() + 5 * 2u64.pow(delivery.attempts);
                return server
                    .save("notification_outbox", &doc.id, Some(revision), &delivery)
                    .await;
            }
            tracing::warn!(target: "gatehouse_server::notifications::worker", event=%doc.id,"notification exhausted retries");
        }
    }
    server
        .store
        .apply(vec![Change {
            kind: "notification_outbox".into(),
            id: doc.id,
            expected_revision: Some(revision),
            value: None,
        }])
        .await?;
    Ok(())
}

async fn deliver_dynamic(
    server: &Gatehouse,
    dest: &StoredNotificationDestination,
    principal: &Principal,
    rule: &NotificationRule,
    event: SessionNotification,
) -> bool {
    let secret = if let Some(cred_id) = dest.credential_id.as_deref() {
        let Ok(vault) = server.vault() else {
            return true;
        };
        match vault
            .resolve_notification(
                Some(gatehouse_vault::Access {
                    actor_id: principal.actor_id,
                    is_admin: principal.is_admin,
                }),
                cred_id,
                &dest.id,
                dest.is_shared_credential_scope(),
            )
            .await
        {
            Ok(token) => Some(token),
            Err(_) => return true,
        }
    } else {
        None
    };
    let Ok(url) = Url::parse(&dest.url) else {
        return true;
    };
    let key = format!("{}-{}", event.session_id, event.sequence);
    match notifications::send_dynamic(
        &server.notification_http_policy,
        DynamicSendParams {
            url: &url,
            kind: dest.kind,
            auth_mode: &dest.auth_mode,
            secret: secret.as_deref().map(String::as_str),
            default_headers: &dest.default_headers,
            rule_request: &rule.request,
            event,
            idempotency_key: &key,
        },
    )
    .await
    {
        Ok(res) => !res.delivered,
        Err(_) => true,
    }
}

pub(super) async fn current_notification_rule(
    server: &Gatehouse,
    delivery: &Delivery,
) -> Result<Option<(NotificationRule, ResolvedTarget, Principal)>, ServerError> {
    let target = if let Some(dest) =
        get_usable_dynamic_destination(server, delivery.owner, &delivery.destination).await?
    {
        ResolvedTarget::Dynamic(Box::new(dest))
    } else if server
        .notifications
        .as_ref()
        .is_some_and(|client| client.is_available(delivery.owner, &delivery.destination))
    {
        ResolvedTarget::Static
    } else {
        return Ok(None);
    };
    let id = delivery.owner.to_string();
    let Some(user) = server.store.get("users", &id).await? else {
        return Ok(None);
    };
    let user: mochiba_accounts::User =
        serde_json::from_value(user.value).map_err(|_| ServerError::Unavailable)?;
    if !user.enabled {
        return Ok(None);
    }
    let session = match server
        .session(&user.principal, &delivery.event.session_id.to_string())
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
    let Some(settings) = server.store.get("notification_rules", &id).await? else {
        return Ok(None);
    };
    if settings.revision != delivery.revision {
        return Ok(None);
    }
    let rules: Vec<NotificationRule> =
        serde_json::from_value(settings.value).map_err(|_| ServerError::Unavailable)?;
    Ok(rules
        .into_iter()
        .find(|r| r.destination == delivery.destination && r.events.contains(&delivery.event.event))
        .map(|rule| (rule, target, user.principal)))
}
