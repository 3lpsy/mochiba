use crate::{Access, Vault, VaultError};
use gatehouse_wire::ProfileId;
use orch_runtime::SecretString;

impl Vault {
    /// Resolve a repository credential for a trusted acquisition service before session creation.
    pub async fn resolve_git(
        &self,
        access: Access,
        credential_id: &str,
        repository: &str,
        profile_id: ProfileId,
    ) -> Result<SecretString, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        let repository =
            gatehouse_wire::canonical_git_repository(repository).map_err(VaultError::Invalid)?;
        let (revision, stored) = {
            let _guard = self.lock.lock().await;
            self.authorized_git(access, credential_id, &repository, profile_id)
                .await?
        };
        let Some(alias) = &stored.policy().source else {
            return self.decrypt(&stored);
        };
        let value = self.resolve_external(&stored, alias).await?;
        let _guard = self.lock.lock().await;
        if self
            .authorized_git(access, credential_id, &repository, profile_id)
            .await?
            .0
            != revision
        {
            return Err(VaultError::Conflict);
        }
        Ok(value)
    }

    async fn authorized_git(
        &self,
        access: Access,
        credential_id: &str,
        repository: &str,
        profile_id: ProfileId,
    ) -> Result<(u64, crate::model::StoredCredential), VaultError> {
        let user = self.user(access.actor_id).await?;
        if !user.principal.is_admin && !user.principal.profiles.contains(&profile_id) {
            return Err(VaultError::Denied);
        }
        let profile = self
            .store
            .get("profiles", &profile_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        if profile
            .value
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            return Err(VaultError::Denied);
        }
        if !user.principal.is_admin {
            let target = profile
                .value
                .get("execution")
                .and_then(|execution| execution.get("type"))
                .and_then(serde_json::Value::as_str)
                .ok_or(VaultError::Denied)?;
            if !user.principal.targets.contains(target) {
                return Err(VaultError::Denied);
            }
        }
        let (revision, stored) = self.load(credential_id).await?;
        stored.policy().metadata.ensure_valid()?;
        self.ensure_use(access, stored.policy()).await?;
        if !stored
            .policy()
            .metadata
            .allowed_profiles
            .contains(&profile_id)
            || stored
                .policy()
                .metadata
                .git
                .as_ref()
                .is_none_or(|git| git.repository != repository)
        {
            return Err(VaultError::Denied);
        }
        Ok((revision, stored))
    }
}

pub(crate) fn ensure_value(
    metadata: &crate::CredentialMetadata,
    value: &str,
) -> Result<(), VaultError> {
    if let Some(git) = &metadata.git {
        let payload: gatehouse_wire::GitCredentialValue = serde_json::from_str(value)
            .map_err(|_| VaultError::Invalid("invalid Git credential JSON"))?;
        payload.ensure_kind(git.kind).map_err(VaultError::Invalid)?;
    }
    Ok(())
}
