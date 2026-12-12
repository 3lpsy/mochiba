use super::{
    store::{
        StoredNotificationDestination, collect_available_destinations, list_dynamic_destinations,
        validate_rule_for_owner,
    },
    test_send::send_test_destination,
    validate::{
        ensure_test_owner_scope, ensure_writable_destination_id, is_manageable, is_visible_to,
        validate_destination_input,
    },
};
use gatehouse_wire::{
    ActorId, NotificationDestinationInput, NotificationDestinationRecord, NotificationRule,
    NotificationTestResult,
};
use mochiba_accounts::User;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{ensure_name, now},
};
use std::future::Future;

/// Enforces full-account scope so delegated/scoped API tokens cannot alter account-wide notifications.
pub async fn ensure_full_account_scope(
    server: &Gatehouse,
    actor: &Principal,
) -> Result<ActorId, ServerError> {
    let (_, account): (_, User) = server
        .document("users", &actor.actor_id.to_string())
        .await?;
    ensure_test_owner_scope(&account, actor)
}

pub trait NotificationDestinations {
    fn list_notification_destinations(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<NotificationDestinationRecord>, ServerError>> + Send;
    fn get_notification_destination(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<NotificationDestinationRecord, ServerError>> + Send;
    fn put_notification_destination(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        input: NotificationDestinationInput,
    ) -> impl Future<Output = Result<NotificationDestinationRecord, ServerError>> + Send;
    fn delete_notification_destination(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn test_notification_destination(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<NotificationTestResult, ServerError>> + Send;
    fn available_notification_destinations(
        &self,
        owner: ActorId,
    ) -> impl Future<Output = Result<Vec<String>, ServerError>> + Send;
    fn validate_notification_rule_for_owner(
        &self,
        owner: ActorId,
        rule: &NotificationRule,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl NotificationDestinations for Gatehouse {
    async fn list_notification_destinations(
        &self,
        actor: &Principal,
    ) -> Result<Vec<NotificationDestinationRecord>, ServerError> {
        ensure_full_account_scope(self, actor).await?;
        let mut records = Vec::new();
        for (revision, dest) in list_dynamic_destinations(self).await? {
            if is_visible_to(&dest, actor) {
                records.push(dest.to_record(revision, is_manageable(&dest, actor)));
            }
        }
        if let Some(static_notifs) = &self.notifications {
            records.extend(static_notifs.static_records(actor.actor_id, actor.is_admin));
        }
        records.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(records)
    }

    async fn get_notification_destination(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<NotificationDestinationRecord, ServerError> {
        ensure_full_account_scope(self, actor).await?;
        ensure_name(id)?;
        if let Some(doc) = self.store.get("notification_destinations", id).await? {
            let dest: StoredNotificationDestination =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if !is_visible_to(&dest, actor) {
                return Err(ServerError::NotFound);
            }
            return Ok(dest.to_record(doc.revision, is_manageable(&dest, actor)));
        }
        if let Some(static_notifs) = &self.notifications
            && let Some(record) = static_notifs
                .static_records(actor.actor_id, actor.is_admin)
                .into_iter()
                .find(|r| r.id == id)
        {
            return Ok(record);
        }
        Err(ServerError::NotFound)
    }

    async fn put_notification_destination(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        input: NotificationDestinationInput,
    ) -> Result<NotificationDestinationRecord, ServerError> {
        ensure_full_account_scope(self, actor).await?;
        ensure_writable_destination_id(self, &input.id)?;
        let _guard = self.mutation.lock().await;
        let current = self
            .store
            .get("notification_destinations", &input.id)
            .await?;
        let (created_at, existing_owner) = if let Some(doc) = &current {
            let prev: StoredNotificationDestination =
                serde_json::from_value(doc.value.clone()).map_err(|_| ServerError::Unavailable)?;
            // Enforce visibility/ownership before revision check to avoid leaking foreign records.
            if !is_visible_to(&prev, actor) {
                return Err(ServerError::NotFound);
            }
            if !is_manageable(&prev, actor) {
                return Err(ServerError::Forbidden);
            }
            if expected_revision != Some(doc.revision) {
                return Err(ServerError::Conflict);
            }
            (prev.created_at, prev.owner_id)
        } else {
            if expected_revision.is_some() {
                return Err(ServerError::Conflict);
            }
            (now(), None)
        };
        let validated = validate_destination_input(self, actor, input, existing_owner).await?;
        let stored = StoredNotificationDestination {
            created_at,
            updated_at: now(),
            ..validated
        };
        self.save(
            "notification_destinations",
            &stored.id,
            expected_revision,
            &stored,
        )
        .await?;
        let doc = self
            .store
            .get("notification_destinations", &stored.id)
            .await?
            .ok_or(ServerError::Unavailable)?;
        Ok(stored.to_record(doc.revision, is_manageable(&stored, actor)))
    }

    async fn delete_notification_destination(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ServerError> {
        ensure_full_account_scope(self, actor).await?;
        ensure_name(id)?;
        if self
            .notifications
            .as_ref()
            .is_some_and(|n| n.is_destination_configured(id))
        {
            return Err(ServerError::Forbidden);
        }
        let _guard = self.mutation.lock().await;
        let doc = self
            .store
            .get("notification_destinations", id)
            .await?
            .ok_or(ServerError::NotFound)?;
        let dest: StoredNotificationDestination =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if !is_visible_to(&dest, actor) {
            return Err(ServerError::NotFound);
        }
        if !is_manageable(&dest, actor) {
            return Err(ServerError::Forbidden);
        }
        if doc.revision != expected_revision {
            return Err(ServerError::Conflict);
        }
        self.store
            .apply(vec![gatehouse_store::Change {
                kind: "notification_destinations".into(),
                id: id.to_owned(),
                expected_revision: Some(expected_revision),
                value: None,
            }])
            .await?;
        self.changed.notify_waiters();
        Ok(())
    }

    async fn test_notification_destination(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<NotificationTestResult, ServerError> {
        ensure_full_account_scope(self, actor).await?;
        send_test_destination(self, actor, id).await
    }

    async fn available_notification_destinations(
        &self,
        owner: ActorId,
    ) -> Result<Vec<String>, ServerError> {
        collect_available_destinations(self, owner).await
    }

    async fn validate_notification_rule_for_owner(
        &self,
        owner: ActorId,
        rule: &NotificationRule,
    ) -> Result<(), ServerError> {
        validate_rule_for_owner(self, owner, rule).await
    }
}
