use crate::{
    Access, Vault, VaultError, audit::AuditEntry, lease_revocation::matched_grant_descriptor,
    model::StoredCredential,
};
use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditTargetKind, CredentialPurpose, HarnessKind, ProfileId,
};
use orch_runtime::SecretString;

const ASSET_ENV_NAME: &str = "ASSET_AUTH";
const MAX_BEARER_BYTES: usize = 8_192;

impl Vault {
    /// Resolve a non-Git asset credential during admin catalog save or manual refetch.
    pub async fn resolve_asset_catalog(
        &self,
        access: Access,
        credential_id: &str,
        source_id: &str,
    ) -> Result<SecretString, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        crate::validation::ensure_id(source_id)?;
        let (revision, stored, grant_id) = {
            let _guard = self.lock.lock().await;
            self.authorized_asset_catalog(access, credential_id, source_id)
                .await?
        };
        let value = match &stored.policy().source {
            None => self.decrypt(&stored)?,
            Some(alias) => {
                let value = self.resolve_external(&stored, alias).await?;
                let _guard = self.lock.lock().await;
                if self
                    .authorized_asset_catalog(access, credential_id, source_id)
                    .await?
                    .0
                    != revision
                {
                    return Err(VaultError::Conflict);
                }
                value
            }
        };
        ensure_bearer_value(&value)?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::LeaseRedeemed,
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: credential_id.to_owned(),
            grant_id,
            session_id: None,
            detail: format!(
                "purpose=asset_fetch scope=catalog source={source_id} version={}",
                stored.policy().version
            ),
        })
        .await?;
        Ok(value)
    }

    /// Resolve a non-Git asset credential during session on-attach refresh.
    pub async fn resolve_asset_for_session(
        &self,
        access: Access,
        credential_id: &str,
        source_id: &str,
        profile_id: ProfileId,
        harness: HarnessKind,
    ) -> Result<SecretString, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        crate::validation::ensure_id(source_id)?;
        let (revision, stored, grant_id) = {
            let _guard = self.lock.lock().await;
            self.authorized_asset_session(access, credential_id, source_id, profile_id, harness)
                .await?
        };
        let value = match &stored.policy().source {
            None => self.decrypt(&stored)?,
            Some(alias) => {
                let value = self.resolve_external(&stored, alias).await?;
                let _guard = self.lock.lock().await;
                if self
                    .authorized_asset_session(access, credential_id, source_id, profile_id, harness)
                    .await?
                    .0
                    != revision
                {
                    return Err(VaultError::Conflict);
                }
                value
            }
        };
        ensure_bearer_value(&value)?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::LeaseRedeemed,
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: credential_id.to_owned(),
            grant_id,
            session_id: None,
            detail: format!(
                "purpose=asset_fetch scope=on_attach source={source_id} profile={profile_id} version={}",
                stored.policy().version
            ),
        })
        .await?;
        Ok(value)
    }

    async fn authorized_asset_catalog(
        &self,
        access: Access,
        credential_id: &str,
        source_id: &str,
    ) -> Result<(u64, StoredCredential, Option<String>), VaultError> {
        self.user(access.actor_id).await?;
        let (revision, stored) = self.load(credential_id).await?;
        stored.policy().metadata.ensure_valid()?;
        let can_manage = self
            .ensure_manage(access, &stored.policy().metadata.owner)
            .await
            .is_ok();
        let can_use = self.ensure_use(access, stored.policy()).await.is_ok();
        if !can_manage && !can_use {
            return Err(VaultError::Denied);
        }
        ensure_asset_metadata(&stored.policy().metadata, source_id)?;
        let grant_id = matched_grant_descriptor(
            stored.policy(),
            access.actor_id,
            &self.active_teams(access.actor_id).await?,
            crate::state::now()?,
        );
        Ok((revision, stored, grant_id))
    }

    pub(crate) async fn authorized_asset_session(
        &self,
        access: Access,
        credential_id: &str,
        source_id: &str,
        profile_id: ProfileId,
        harness: HarnessKind,
    ) -> Result<(u64, StoredCredential, Option<String>), VaultError> {
        let user = self.user(access.actor_id).await?;
        if !user.principal.is_admin && !user.principal.profiles.contains(&profile_id) {
            return Err(VaultError::Denied);
        }
        let profile = self
            .store
            .get("profiles", &profile_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let is_enabled = profile
            .value
            .get("enabled")
            .and_then(serde_json::Value::as_bool);
        let target = profile
            .value
            .get("execution")
            .and_then(|execution| execution.get("type"))
            .and_then(serde_json::Value::as_str);
        if is_enabled != Some(true)
            || (!user.principal.is_admin
                && !target.is_some_and(|t| user.principal.targets.contains(t)))
        {
            return Err(VaultError::Denied);
        }
        let (revision, stored) = self.load(credential_id).await?;
        stored.policy().metadata.ensure_valid()?;
        self.ensure_use(access, stored.policy()).await?;
        ensure_asset_metadata(&stored.policy().metadata, source_id)?;
        if !stored
            .policy()
            .metadata
            .allowed_profiles
            .contains(&profile_id)
            || !stored
                .policy()
                .metadata
                .allowed_harnesses
                .contains(&harness)
        {
            return Err(VaultError::Denied);
        }
        let grant_id = matched_grant_descriptor(
            stored.policy(),
            access.actor_id,
            &self.active_teams(access.actor_id).await?,
            crate::state::now()?,
        );
        Ok((revision, stored, grant_id))
    }
}

fn ensure_asset_metadata(
    metadata: &crate::CredentialMetadata,
    source_id: &str,
) -> Result<(), VaultError> {
    if !metadata.is_active
        || metadata.git.is_some()
        || metadata.ai.is_some()
        || !metadata
            .allowed_environment_names
            .iter()
            .any(|n| n == ASSET_ENV_NAME)
        || !metadata
            .allowed_deliveries
            .iter()
            .any(|d| d.purpose == CredentialPurpose::AssetFetch && d.recipient == source_id)
    {
        return Err(VaultError::Denied);
    }
    Ok(())
}

fn ensure_bearer_value(secret: &SecretString) -> Result<(), VaultError> {
    let raw = secret.expose_secret();
    if raw.is_empty()
        || raw.len() > MAX_BEARER_BYTES
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
    {
        return Err(VaultError::Invalid(
            "asset credential must be a single-line Bearer token",
        ));
    }
    Ok(())
}
