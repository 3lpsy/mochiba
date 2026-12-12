use super::store::StoredNotificationDestination;
use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, NotificationAuthMode, NotificationDestinationInput,
};
use mochiba_accounts::User;
use mochiba_state::{Gatehouse, Principal, ServerError};
use url::Url;

pub(super) async fn validate_destination_input(
    server: &Gatehouse,
    actor: &Principal,
    input: NotificationDestinationInput,
    existing_owner: Option<ActorId>,
) -> Result<StoredNotificationDestination, ServerError> {
    if input.label.trim().is_empty()
        || input.label.len() > 128
        || input.label.chars().any(char::is_control)
    {
        return Err(ServerError::Invalid);
    }
    let effective_owner = existing_owner.unwrap_or(actor.actor_id);
    let has_other_users = input.users.iter().any(|u| *u != effective_owner);
    if (input.shared || has_other_users) && !actor.is_admin {
        return Err(ServerError::Forbidden);
    }
    for uid in &input.users {
        let (_, user): (_, User) = server
            .document("users", &uid.to_string())
            .await
            .map_err(|_| ServerError::Invalid)?;
        if !user.enabled {
            return Err(ServerError::Invalid);
        }
    }
    let parsed_url = Url::parse(&input.url).map_err(|_| ServerError::Invalid)?;
    notifications::validate_destination_url(&parsed_url, &server.notification_http_policy)
        .map_err(|_| ServerError::Invalid)?;
    notifications::validate_default_headers(&input.default_headers, &input.auth_mode)
        .map_err(|_| ServerError::Invalid)?;
    if input.auth_mode != NotificationAuthMode::None && input.credential_id.is_none() {
        return Err(ServerError::Invalid);
    }
    let is_shared_scope = input.shared || has_other_users;
    if let Some(cred_id) = input.credential_id.as_deref() {
        validate_notification_credential(
            server,
            actor,
            effective_owner,
            cred_id,
            &input.id,
            is_shared_scope,
        )
        .await?;
    }
    let owner_id = if is_shared_scope {
        None
    } else {
        Some(effective_owner)
    };
    Ok(StoredNotificationDestination {
        id: input.id,
        label: input.label.trim().to_owned(),
        kind: input.kind,
        url: parsed_url.to_string(),
        owner_id,
        shared: input.shared,
        users: input.users,
        enabled: input.enabled,
        credential_id: input.credential_id,
        auth_mode: input.auth_mode,
        default_headers: input.default_headers,
        created_at: 0,
        updated_at: 0,
    })
}

async fn validate_notification_credential(
    server: &Gatehouse,
    actor: &Principal,
    effective_owner: ActorId,
    credential_id: &str,
    destination_id: &str,
    is_shared_scope: bool,
) -> Result<(), ServerError> {
    let vault = server.vault()?;
    let access = gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    };
    let record = if is_shared_scope {
        vault.get(access, credential_id).await?
    } else if effective_owner == actor.actor_id {
        vault.get_usable(access, credential_id).await?
    } else {
        // Admin editing another user's personal destination validates against the owner's use rights.
        vault
            .authorized_credential_for_actor(effective_owner, credential_id)
            .await?
    };
    let meta = &record.metadata;
    if !meta.is_active
        || meta.git.is_some()
        || meta.ai.is_some()
        || !meta
            .allowed_deliveries
            .iter()
            .any(|d| d.purpose == CredentialPurpose::Notification && d.recipient == destination_id)
    {
        return Err(ServerError::Forbidden);
    }
    if is_shared_scope && meta.owner != CredentialOwner::Server {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

pub(super) fn is_visible_to(dest: &StoredNotificationDestination, actor: &Principal) -> bool {
    actor.is_admin || dest.is_accessible_to(actor.actor_id)
}

pub(super) fn is_manageable(dest: &StoredNotificationDestination, actor: &Principal) -> bool {
    actor.is_admin
        || (!dest.shared
            && dest.owner_id == Some(actor.actor_id)
            && dest.users.iter().all(|u| *u == actor.actor_id))
}

pub(super) fn check_rate_limit(
    entries: &mut std::collections::VecDeque<u64>,
    now_secs: u64,
    max_per_minute: usize,
) -> bool {
    let cutoff = now_secs.saturating_sub(60);
    while entries.front().is_some_and(|&ts| ts <= cutoff) {
        entries.pop_front();
    }
    if entries.len() >= max_per_minute {
        return false;
    }
    entries.push_back(now_secs);
    true
}

pub(super) fn ensure_writable_destination_id(
    server: &Gatehouse,
    id: &str,
) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(id)?;
    if server
        .notifications
        .as_ref()
        .is_some_and(|n| n.is_destination_configured(id))
    {
        // A file destination is read-only through the API, like its delete.
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

pub(super) fn synthetic_test_event(
    kind: gatehouse_wire::NotificationDestinationKind,
) -> (
    gatehouse_wire::NotificationRequest,
    gatehouse_wire::SessionNotification,
) {
    let event = gatehouse_wire::SessionNotification {
        event: gatehouse_wire::NotificationEvent::TurnCompleted,
        session_id: gatehouse_wire::SessionId::new(),
        sequence: 0,
    };
    let request = match kind {
        gatehouse_wire::NotificationDestinationKind::Ntfy => {
            gatehouse_wire::NotificationRequest::Ntfy
        }
        gatehouse_wire::NotificationDestinationKind::Webhook => {
            gatehouse_wire::NotificationRequest::Http {
                method: gatehouse_wire::NotificationMethod::Post,
                content_type: "application/json".into(),
                headers: std::collections::BTreeMap::new(),
                body: r#"{"event":"{{event}}","session":"{{session}}","test":true}"#.into(),
            }
        }
    };
    (request, event)
}

pub(super) fn ensure_test_owner_scope(
    account: &User,
    actor: &Principal,
) -> Result<ActorId, ServerError> {
    if !account.enabled
        || !(actor.is_admin
            || (!account.principal.is_admin
                && account.principal.profiles.is_subset(&actor.profiles)
                && account.principal.targets.is_subset(&actor.targets)))
    {
        return Err(ServerError::Forbidden);
    }
    Ok(actor.actor_id)
}
