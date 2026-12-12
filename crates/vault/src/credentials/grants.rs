use crate::{
    Access, CredentialRecord, UseGrant, Vault, VaultError,
    audit::{AuditEntry, grant_descriptor},
};
use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditTargetKind, CredentialOwner, CredentialSubject,
};

impl Vault {
    pub async fn grants(&self, access: Access, id: &str) -> Result<Vec<UseGrant>, VaultError> {
        crate::validation::ensure_id(id)?;
        let (_, stored) = self.load(id).await?;
        self.ensure_manage(access, &stored.policy().metadata.owner)
            .await?;
        Ok(stored.into_policy().grants)
    }

    pub async fn grant(
        &self,
        access: Access,
        id: &str,
        grant: UseGrant,
        expected_revision: u64,
    ) -> Result<CredentialRecord, VaultError> {
        grant.ensure_valid()?;
        let _guard = self.lock.lock().await;
        let (revision, stored) = self.load(id).await?;
        self.ensure_manage(access, &stored.policy().metadata.owner)
            .await?;
        if stored.policy().metadata.owner != CredentialOwner::Server {
            return Err(VaultError::Denied);
        }
        if revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        if grant.is_active {
            match &grant.subject {
                CredentialSubject::User(actor) => {
                    self.user(*actor).await?;
                }
                CredentialSubject::Team(id) => {
                    let team = self
                        .store
                        .get("teams", id)
                        .await?
                        .ok_or(VaultError::Denied)?;
                    let team: crate::Team = serde_json::from_value(team.value)?;
                    if !team.is_active {
                        return Err(VaultError::Denied);
                    }
                }
            }
        }
        let secret = self.decrypt(&stored)?;
        let mut policy = stored.into_policy();
        let descriptor = grant_descriptor(id, &grant.subject);
        let action = if let Some(existing) = policy
            .grants
            .iter_mut()
            .find(|existing| existing.subject == grant.subject)
        {
            *existing = grant.clone();
            if grant.is_active {
                CredentialAuditAction::GrantUpdated
            } else {
                CredentialAuditAction::GrantDeactivated
            }
        } else {
            if policy.grants.len() >= 1000 {
                return Err(VaultError::Invalid("grant capacity"));
            }
            policy.grants.push(grant.clone());
            if grant.is_active {
                CredentialAuditAction::GrantCreated
            } else {
                CredentialAuditAction::GrantDeactivated
            }
        };
        let saved = self
            .save(Some(revision), self.encrypt(policy, &secret)?)
            .await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action,
            target_kind: CredentialAuditTargetKind::Grant,
            target_id: id.to_owned(),
            grant_id: Some(descriptor),
            session_id: None,
            detail: format!(
                "active={} expires={}",
                grant.is_active,
                grant
                    .expires_at_unix_seconds
                    .map_or_else(|| "none".into(), |ts| ts.to_string())
            ),
        })
        .await?;
        self.notify_revocation(
            id,
            if grant.is_active {
                "grant_changed"
            } else {
                "grant_revoked"
            },
        );
        Ok(saved)
    }

    pub async fn set_active(
        &self,
        access: Access,
        id: &str,
        is_active: bool,
        expected_revision: u64,
    ) -> Result<CredentialRecord, VaultError> {
        let _guard = self.lock.lock().await;
        let (revision, stored) = self.load(id).await?;
        self.ensure_manage(access, &stored.policy().metadata.owner)
            .await?;
        if revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        let secret = self.decrypt(&stored)?;
        let mut policy = stored.into_policy();
        policy.metadata.is_active = is_active;
        policy.version = policy.version.checked_add(1).ok_or(VaultError::Conflict)?;
        let saved = self
            .save(Some(revision), self.encrypt(policy, &secret)?)
            .await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: if is_active {
                CredentialAuditAction::CredentialActivated
            } else {
                CredentialAuditAction::CredentialDeactivated
            },
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: id.to_owned(),
            grant_id: None,
            session_id: None,
            detail: format!("version={} active={is_active}", saved.version),
        })
        .await?;
        self.notify_revocation(
            id,
            if is_active {
                "activated"
            } else {
                "deactivated"
            },
        );
        Ok(saved)
    }
}
