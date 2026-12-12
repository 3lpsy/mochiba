use crate::{Access, CredentialMetadata, CredentialRecord, Vault, VaultError};
use gatehouse_wire::{ActorId, CredentialPurpose, ProfileId};
use zeroize::Zeroizing;

impl Vault {
    /// Verifies `target_actor` is enabled and has active use rights on `credential_id`.
    pub async fn authorized_credential_for_actor(
        &self,
        target_actor: ActorId,
        credential_id: &str,
    ) -> Result<CredentialRecord, VaultError> {
        let _guard = self.lock.lock().await;
        let user = self.user(target_actor).await?;
        let (revision, stored) = self.load(credential_id).await?;
        let access = Access {
            actor_id: target_actor,
            is_admin: user.principal.is_admin,
        };
        self.ensure_use(access, stored.policy()).await?;
        Ok(stored.record(revision))
    }

    pub(crate) async fn ensure_profile_access(
        &self,
        access: Access,
        profile_id: ProfileId,
    ) -> Result<(), VaultError> {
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
        Ok(())
    }

    pub(crate) async fn resolve_stored_value<F, Fut>(
        &self,
        stored: &crate::model::StoredCredential,
        revision: u64,
        recheck: F,
    ) -> Result<Zeroizing<String>, VaultError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<u64, VaultError>>,
    {
        let Some(alias) = &stored.policy().source else {
            let secret = self.decrypt(stored)?;
            return Ok(Zeroizing::new(secret.expose_secret().to_owned()));
        };
        let secret = self.resolve_external(stored, alias).await?;
        let _guard = self.lock.lock().await;
        if recheck().await? != revision {
            return Err(VaultError::Conflict);
        }
        Ok(Zeroizing::new(secret.expose_secret().to_owned()))
    }
}

pub(super) fn is_git_hosting_delivery(
    metadata: &CredentialMetadata,
    repo_recipient: Option<&str>,
    host_recipients: &[String],
) -> bool {
    metadata.allowed_deliveries.iter().any(|delivery| {
        delivery.purpose == CredentialPurpose::GitHosting
            && (host_recipients.contains(&delivery.recipient)
                || repo_recipient.is_some_and(|repo| delivery.recipient == repo))
    })
}

pub(super) fn validate_token(raw: &str) -> Result<Zeroizing<String>, VaultError> {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty()
        || trimmed.len() > 32_768
        || !trimmed.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(VaultError::Invalid("invalid Git hosting token"));
    }
    Ok(Zeroizing::new(trimmed.to_owned()))
}

pub(super) fn validate_username(raw: &str) -> Result<Zeroizing<String>, VaultError> {
    if raw.is_empty()
        || raw.len() > 256
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b':')
    {
        return Err(VaultError::Invalid("invalid Git push username"));
    }
    Ok(Zeroizing::new(raw.to_owned()))
}
