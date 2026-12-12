use crate::{
    Access, Vault, VaultError,
    audit::{AuditEntry, grant_descriptor},
    lease_cleanup::LEASE_KIND,
};
use gatehouse_wire::{
    ActorId, CredentialAuditAction, CredentialAuditTargetKind, CredentialLease, CredentialOwner,
    CredentialSubject, SessionId,
};

impl Vault {
    /// Revokes every stored lease for a session and records metadata-only audit entries.
    pub async fn revoke_leases_for_session(
        &self,
        access: Access,
        session_id: SessionId,
        reason: &str,
    ) -> Result<usize, VaultError> {
        let _guard = self.lock.lock().await;
        self.revoke_matching_leases_locked(access, |lease| lease.session_id == session_id, reason)
            .await
    }

    /// Revokes every stored lease belonging to a disabled actor.
    pub async fn revoke_leases_for_actor(
        &self,
        access: Access,
        actor_id: ActorId,
        reason: &str,
    ) -> Result<usize, VaultError> {
        let _guard = self.lock.lock().await;
        self.revoke_matching_leases_locked(access, |lease| lease.actor_id == actor_id, reason)
            .await
    }

    /// Revokes stored leases whose actor no longer holds valid access to the credential.
    pub async fn revoke_unauthorized_leases(
        &self,
        access: Access,
        credential_id: Option<&str>,
        reason: &str,
    ) -> Result<usize, VaultError> {
        let _guard = self.lock.lock().await;
        let now = crate::state::now()?;
        let mut to_revoke = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page(LEASE_KIND, after.as_deref(), 200)
                .await?;
            for document in page.documents {
                let Ok(lease) = serde_json::from_value::<CredentialLease>(document.value) else {
                    continue;
                };
                if credential_id.is_some_and(|id| lease.credential_id != id) {
                    continue;
                }
                let authorized = self
                    .is_credential_authorized_for_actor_locked(
                        lease.actor_id,
                        &lease.credential_id,
                        now,
                    )
                    .await?;
                if !authorized {
                    to_revoke.push((document.id, document.revision, lease));
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        self.apply_lease_revocations(access, to_revoke, reason)
            .await
    }

    /// Returns every distinct credential ID currently referenced by active leases for a session.
    pub async fn session_leased_credentials(
        &self,
        session_id: SessionId,
    ) -> Result<Vec<String>, VaultError> {
        let mut credentials = std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page(LEASE_KIND, after.as_deref(), 200)
                .await?;
            for document in page.documents {
                if let Ok(lease) = serde_json::from_value::<CredentialLease>(document.value)
                    && lease.session_id == session_id
                {
                    credentials.insert(lease.credential_id);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(credentials.into_iter().collect())
    }

    async fn revoke_matching_leases_locked<F>(
        &self,
        access: Access,
        predicate: F,
        reason: &str,
    ) -> Result<usize, VaultError>
    where
        F: Fn(&CredentialLease) -> bool,
    {
        let mut to_revoke = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page(LEASE_KIND, after.as_deref(), 200)
                .await?;
            for document in page.documents {
                let Ok(lease) = serde_json::from_value::<CredentialLease>(document.value) else {
                    continue;
                };
                if predicate(&lease) {
                    to_revoke.push((document.id, document.revision, lease));
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        self.apply_lease_revocations(access, to_revoke, reason)
            .await
    }

    async fn apply_lease_revocations(
        &self,
        access: Access,
        records: Vec<(String, u64, CredentialLease)>,
        reason: &str,
    ) -> Result<usize, VaultError> {
        if records.is_empty() {
            return Ok(0);
        }
        let pairs: Vec<(String, u64)> = records
            .iter()
            .map(|(id, revision, _)| (id.clone(), *revision))
            .collect();
        let count = self.delete_lease_batch(&pairs).await?;
        for (id, _, lease) in records {
            self.record_audit(AuditEntry {
                actor_user_id: access.actor_id,
                action: CredentialAuditAction::LeaseRevoked,
                target_kind: CredentialAuditTargetKind::Lease,
                target_id: id,
                grant_id: None,
                session_id: Some(lease.session_id),
                detail: format!(
                    "credential={} version={} reason={reason}",
                    lease.credential_id, lease.version
                ),
            })
            .await?;
        }
        let _ = self
            .store
            .purge_deleted(LEASE_KIND, u64::try_from(count).unwrap_or(1000).min(1000))
            .await;
        Ok(count)
    }
}

pub(crate) fn matched_grant_descriptor(
    policy: &crate::model::SecretPolicy,
    actor_id: ActorId,
    active_teams: &[String],
    now: u64,
) -> Option<String> {
    match &policy.metadata.owner {
        CredentialOwner::User(owner) if *owner == actor_id => Some(format!("owner:{owner}")),
        CredentialOwner::Server => policy
            .grants
            .iter()
            .find(|grant| {
                grant.is_active
                    && grant
                        .expires_at_unix_seconds
                        .is_none_or(|expiry| now < expiry)
                    && match &grant.subject {
                        CredentialSubject::User(user) => *user == actor_id,
                        CredentialSubject::Team(team) => active_teams.contains(team),
                    }
            })
            .map(|grant| grant_descriptor(&policy.metadata.id, &grant.subject)),
        CredentialOwner::User(_) => None,
    }
}
