use gatehouse_wire::{
    ActorId, NotificationAuthMode, NotificationDestinationKind, NotificationDestinationRecord,
    NotificationDestinationSource,
};
use mochiba_state::{Gatehouse, ServerError, service::ensure_name};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredNotificationDestination {
    pub id: String,
    pub label: String,
    pub kind: NotificationDestinationKind,
    pub url: String,
    pub owner_id: Option<ActorId>,
    pub shared: bool,
    pub users: BTreeSet<ActorId>,
    pub enabled: bool,
    pub credential_id: Option<String>,
    pub auth_mode: NotificationAuthMode,
    pub default_headers: BTreeMap<String, String>,
    pub created_at: u64,
    pub updated_at: u64,
}

impl StoredNotificationDestination {
    pub(crate) fn is_accessible_to(&self, actor_id: ActorId) -> bool {
        self.shared || self.owner_id == Some(actor_id) || self.users.contains(&actor_id)
    }

    pub(crate) fn is_shared_credential_scope(&self) -> bool {
        self.shared || self.owner_id.is_none()
    }

    pub(crate) fn to_record(
        &self,
        revision: u64,
        is_manageable: bool,
    ) -> NotificationDestinationRecord {
        let url = if is_manageable {
            self.url.clone()
        } else {
            url::Url::parse(&self.url).map_or_else(
                |_| "https://hidden/***".into(),
                |u| notifications::redact_url_path(&u),
            )
        };
        NotificationDestinationRecord {
            id: self.id.clone(),
            label: self.label.clone(),
            kind: self.kind,
            url,
            owner_id: self.owner_id,
            shared: self.shared,
            users: if is_manageable {
                self.users.clone()
            } else {
                BTreeSet::new()
            },
            enabled: self.enabled,
            credential_id: is_manageable.then(|| self.credential_id.clone()).flatten(),
            auth_mode: self.auth_mode.clone(),
            default_headers: if is_manageable {
                self.default_headers.clone()
            } else {
                BTreeMap::new()
            },
            revision: Some(revision),
            source: NotificationDestinationSource::Dynamic,
            read_only: !is_manageable,
            has_credential: self.credential_id.is_some(),
        }
    }
}

pub(crate) async fn get_usable_dynamic_destination(
    server: &Gatehouse,
    owner: ActorId,
    id: &str,
) -> Result<Option<StoredNotificationDestination>, ServerError> {
    if ensure_name(id).is_err() {
        return Ok(None);
    }
    let Some(doc) = server.store.get("notification_destinations", id).await? else {
        return Ok(None);
    };
    let dest: StoredNotificationDestination =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    if dest.enabled && dest.is_accessible_to(owner) {
        Ok(Some(dest))
    } else {
        Ok(None)
    }
}

pub(super) async fn list_dynamic_destinations(
    server: &Gatehouse,
) -> Result<Vec<(u64, StoredNotificationDestination)>, ServerError> {
    let mut after = None;
    let mut out = Vec::new();
    loop {
        let page = server
            .store
            .list_page("notification_destinations", after.as_deref(), 100)
            .await?;
        for doc in page.documents {
            let dest: StoredNotificationDestination =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            out.push((doc.revision, dest));
            if out.len() > 2048 {
                return Err(ServerError::Unavailable);
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(out);
        }
    }
}

pub(super) async fn collect_available_destinations(
    server: &Gatehouse,
    owner: ActorId,
) -> Result<Vec<String>, ServerError> {
    let mut names = BTreeSet::new();
    for (_, dest) in list_dynamic_destinations(server).await? {
        if dest.enabled && dest.is_accessible_to(owner) {
            names.insert(dest.id);
        }
    }
    if let Some(static_notifs) = &server.notifications {
        for name in static_notifs.available(owner) {
            names.insert(name);
        }
    }
    Ok(names.into_iter().collect())
}

pub(super) async fn validate_rule_for_owner(
    server: &Gatehouse,
    owner: ActorId,
    rule: &gatehouse_wire::NotificationRule,
) -> Result<(), ServerError> {
    if rule.events.is_empty() {
        return Err(ServerError::Invalid);
    }
    if let Some(dest) = get_usable_dynamic_destination(server, owner, &rule.destination).await? {
        notifications::validate_for_auth(&rule.request, &dest.auth_mode)
            .map_err(|_| ServerError::Invalid)?;
        return Ok(());
    }
    if let Some(static_notifs) = &server.notifications {
        static_notifs
            .validate_rule(owner, rule)
            .map_err(|_| ServerError::Invalid)?;
        return Ok(());
    }
    Err(ServerError::Invalid)
}
