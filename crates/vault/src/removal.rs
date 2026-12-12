use crate::{Access, Vault, VaultError, audit::AuditEntry, lease_cleanup::LEASE_KIND};
use gatehouse_store::Change;
use gatehouse_wire::{CredentialAuditAction, CredentialAuditTargetKind, CredentialLease};

impl Vault {
    /// Tombstones a credential, which drops its sealed value. Callers check references held
    /// outside the vault first; unexpired leases are checked here, under the vault lock.
    pub async fn delete(
        &self,
        access: Access,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), VaultError> {
        let _guard = self.lock.lock().await;
        self.ensure_admin(access).await?;
        let (revision, _) = self.load(id).await?;
        if revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        let now = crate::state::now()?;
        if self
            .is_any(LEASE_KIND, |value| {
                serde_json::from_value::<CredentialLease>(value.clone()).is_ok_and(|lease| {
                    lease.credential_id == id && lease.expires_at_unix_seconds > now
                })
            })
            .await?
        {
            return Err(VaultError::Conflict);
        }
        self.tombstone("credentials", id, expected_revision).await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::CredentialDeleted,
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: id.to_owned(),
            grant_id: None,
            session_id: None,
            detail: "deleted".into(),
        })
        .await?;
        self.notify_revocation(id, "deleted");
        Ok(())
    }

    /// Deletes a team; grants naming it stay in place and admit no one until it is created again.
    pub async fn delete_team(
        &self,
        access: Access,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), VaultError> {
        let _guard = self.lock.lock().await;
        self.ensure_admin(access).await?;
        let current = self.team(access, id).await?;
        if current.revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        self.tombstone("teams", id, expected_revision).await?;
        let team = &current.team;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::TeamDeleted,
            target_kind: CredentialAuditTargetKind::Team,
            target_id: team.id.clone(),
            grant_id: None,
            session_id: None,
            detail: format!("members={}", team.members.len()),
        })
        .await
    }

    async fn is_any(
        &self,
        kind: &str,
        mut is_match: impl FnMut(&serde_json::Value) -> bool,
    ) -> Result<bool, VaultError> {
        let mut after = None;
        loop {
            let page = self.store.list_page(kind, after.as_deref(), 200).await?;
            if page
                .documents
                .iter()
                .any(|document| is_match(&document.value))
            {
                return Ok(true);
            }
            after = page.next;
            if after.is_none() {
                return Ok(false);
            }
        }
    }

    async fn tombstone(&self, kind: &str, id: &str, revision: u64) -> Result<(), VaultError> {
        self.store
            .apply(vec![Change {
                kind: kind.into(),
                id: id.into(),
                expected_revision: Some(revision),
                value: None,
            }])
            .await?;
        Ok(())
    }
}
