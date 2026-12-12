use crate::{
    Access, CredentialMetadata, CredentialRecord, Vault, VaultError,
    audit::AuditEntry,
    model::{SecretPolicy, ValueOrigin},
};
use gatehouse_wire::{CredentialAuditAction, CredentialAuditTargetKind, CredentialOwner};
use orch_runtime::SecretString;

impl Vault {
    pub async fn put(
        &self,
        access: Access,
        metadata: CredentialMetadata,
        secret: SecretString,
        expected_revision: Option<u64>,
    ) -> Result<CredentialRecord, VaultError> {
        self.put_from(access, metadata, secret, None, expected_revision)
            .await
    }

    pub async fn put_from(
        &self,
        access: Access,
        metadata: CredentialMetadata,
        secret: SecretString,
        source: Option<String>,
        expected_revision: Option<u64>,
    ) -> Result<CredentialRecord, VaultError> {
        self.put_inner(access, metadata, secret, source, expected_revision, false)
            .await
    }

    pub(crate) async fn put_inner(
        &self,
        access: Access,
        metadata: CredentialMetadata,
        secret: SecretString,
        source: Option<String>,
        expected_revision: Option<u64>,
        is_metadata_only: bool,
    ) -> Result<CredentialRecord, VaultError> {
        metadata.ensure_valid()?;
        if let Some(alias) = &source {
            if metadata.owner != gatehouse_wire::CredentialOwner::Server {
                return Err(VaultError::Denied);
            }
            self.ensure_manage(access, &metadata.owner).await?;
            if !self.providers.contains(alias) || !secret.expose_secret().is_empty() {
                return Err(VaultError::Invalid("invalid external secret binding"));
            }
        } else {
            super::validate_value(&metadata, &secret)?;
        }
        let _guard = self.lock.lock().await;
        self.ensure_ai_binding(&metadata).await?;
        self.ensure_manage(access, &metadata.owner).await?;
        let user = self.user(access.actor_id).await?;
        // An allow-list may name a profile created later; one that exists must be enabled.
        for profile in &metadata.allowed_profiles {
            if !user.principal.is_admin && !user.principal.profiles.contains(profile) {
                return Err(VaultError::Denied);
            }
            let stored = self.store.get("profiles", &profile.to_string()).await?;
            if stored.is_some_and(|stored| {
                stored
                    .value
                    .get("enabled")
                    .and_then(serde_json::Value::as_bool)
                    != Some(true)
            }) {
                return Err(VaultError::Denied);
            }
        }
        let (version, value_version, grants) = match self.load(&metadata.id).await {
            Ok((revision, stored)) => {
                self.ensure_manage(access, &stored.policy().metadata.owner)
                    .await?;
                if expected_revision != Some(revision) {
                    return Err(VaultError::Conflict);
                }
                if stored.policy().metadata.owner != metadata.owner {
                    return Err(VaultError::Denied);
                }
                let value_version = if is_metadata_only {
                    (
                        stored.policy().value_version(),
                        stored.policy().value_origin(),
                        stored.policy().api_value_version(),
                    )
                } else {
                    let next = stored.policy().value_version().checked_add(1);
                    let next = next.ok_or(VaultError::Conflict)?;
                    (next, ValueOrigin::Api, next)
                };
                (
                    stored
                        .policy()
                        .version
                        .checked_add(1)
                        .ok_or(VaultError::Conflict)?,
                    value_version,
                    stored.into_policy().grants,
                )
            }
            Err(VaultError::Missing) if expected_revision.is_none() => {
                (1, (1, ValueOrigin::Api, 1), Vec::new())
            }
            Err(error) => return Err(error),
        };
        let stored = self.encrypt(
            SecretPolicy {
                source,
                metadata,
                version,
                value_version: Some(value_version.0),
                value_origin: Some(value_version.1),
                api_value_version: Some(value_version.2),
                grants,
            },
            &secret,
        )?;
        let saved = self.save(expected_revision, stored).await?;
        self.record_put_audit(access, &saved, is_metadata_only)
            .await?;
        Ok(saved)
    }

    async fn record_put_audit(
        &self,
        access: Access,
        saved: &CredentialRecord,
        is_metadata_only: bool,
    ) -> Result<(), VaultError> {
        let action = if saved.version == 1 {
            CredentialAuditAction::CredentialCreated
        } else if is_metadata_only {
            CredentialAuditAction::CredentialUpdated
        } else {
            CredentialAuditAction::CredentialRotated
        };
        let owner = match saved.metadata.owner {
            CredentialOwner::Server => "server",
            CredentialOwner::User(_) => "user",
        };
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action,
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: saved.metadata.id.clone(),
            grant_id: None,
            session_id: None,
            detail: format!(
                "version={} owner={owner} active={}",
                saved.version, saved.metadata.is_active
            ),
        })
        .await?;
        if saved.version > 1 || !saved.metadata.is_active {
            let reason = if !saved.metadata.is_active {
                "deactivated"
            } else if is_metadata_only {
                "updated"
            } else {
                "rotated"
            };
            self.notify_revocation(&saved.metadata.id, reason);
        }
        Ok(())
    }
}
