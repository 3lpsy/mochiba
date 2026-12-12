use super::checks::{is_git_hosting_delivery, validate_token, validate_username};
use crate::{Access, Vault, VaultError, audit::AuditEntry};
use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditTargetKind, GitCredentialKind, GitCredentialValue,
    ProfileId, canonical_git_repository, forge_host_recipients, git_credential_recipient,
};
use zeroize::Zeroizing;

impl Vault {
    /// Resolves HTTPS Git push/fetch credentials (`(username, token)`) for an exact repository.
    pub async fn resolve_forge_push(
        &self,
        access: Access,
        credential_id: &str,
        repository: &str,
        profile_id: ProfileId,
        fallback_username: Option<&str>,
    ) -> Result<(Zeroizing<String>, Zeroizing<String>), VaultError> {
        crate::validation::ensure_id(credential_id)?;
        let canonical = canonical_git_repository(repository).map_err(VaultError::Invalid)?;
        let parsed = url::Url::parse(&canonical).map_err(|_| VaultError::Invalid("invalid URL"))?;
        if parsed.scheme() != "https" {
            return Err(VaultError::Denied);
        }
        let host = parsed
            .host_str()
            .ok_or(VaultError::Invalid("missing host"))?;
        let host_recipients = forge_host_recipients(host).map_err(VaultError::Invalid)?;
        let repo_recipient = git_credential_recipient(&canonical).map_err(VaultError::Invalid)?;
        let (revision, stored) = {
            let _guard = self.lock.lock().await;
            self.authorized_forge_push(
                access,
                credential_id,
                &canonical,
                &repo_recipient,
                &host_recipients,
                profile_id,
            )
            .await?
        };
        let (username, token) = if stored.policy().metadata.git.is_some() {
            let secret = self
                .resolve_git(access, credential_id, &canonical, profile_id)
                .await?;
            match serde_json::from_str::<GitCredentialValue>(secret.expose_secret())
                .map_err(|_| VaultError::Invalid("invalid Git credential JSON"))?
            {
                GitCredentialValue::HttpsToken { username, token } => {
                    (validate_username(&username)?, validate_token(&token)?)
                }
                GitCredentialValue::SshKey { .. } => return Err(VaultError::Denied),
            }
        } else {
            let user = validate_username(fallback_username.unwrap_or("git"))?;
            let raw = self
                .resolve_stored_value(&stored, revision, || async {
                    self.authorized_forge_push(
                        access,
                        credential_id,
                        &canonical,
                        &repo_recipient,
                        &host_recipients,
                        profile_id,
                    )
                    .await
                    .map(|(rev, _)| rev)
                })
                .await?;
            (user, validate_token(&raw)?)
        };
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::LeaseRedeemed,
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: credential_id.to_owned(),
            grant_id: None,
            session_id: None,
            detail: format!("purpose=git_hosting push_host={host}"),
        })
        .await?;
        Ok((username, token))
    }

    async fn authorized_forge_push(
        &self,
        access: Access,
        credential_id: &str,
        canonical_repo: &str,
        repo_recipient: &str,
        host_recipients: &[String],
        profile_id: ProfileId,
    ) -> Result<(u64, crate::model::StoredCredential), VaultError> {
        self.ensure_profile_access(access, profile_id).await?;
        let (revision, stored) = self.load(credential_id).await?;
        self.ensure_use(access, stored.policy()).await?;
        let meta = &stored.policy().metadata;
        if meta.ai.is_some() || !meta.allowed_profiles.contains(&profile_id) {
            return Err(VaultError::Denied);
        }
        let matches = if let Some(git) = &meta.git {
            git.kind == GitCredentialKind::HttpsToken && git.repository == canonical_repo
        } else {
            is_git_hosting_delivery(meta, Some(repo_recipient), host_recipients)
        };
        if !matches {
            return Err(VaultError::Denied);
        }
        Ok((revision, stored))
    }
}
