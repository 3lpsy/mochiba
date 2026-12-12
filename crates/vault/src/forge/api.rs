use super::checks::{is_git_hosting_delivery, validate_token};
use crate::{Access, Vault, VaultError, audit::AuditEntry};
use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditTargetKind, GitCredentialKind, GitCredentialValue,
    ProfileId, canonical_git_repository, forge_host_recipients, git_credential_recipient,
    is_git_host_affinity,
};
use zeroize::Zeroizing;

impl Vault {
    /// Resolves a Git hosting API token (legacy `metadata.git` or `CredentialPurpose::GitHosting`).
    pub async fn resolve_forge_api(
        &self,
        access: Access,
        credential_id: &str,
        repository: Option<&str>,
        api_host: &str,
        profile_id: ProfileId,
    ) -> Result<Zeroizing<String>, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        let host_recipients = forge_host_recipients(api_host).map_err(VaultError::Invalid)?;
        let canonical_repo = repository
            .map(canonical_git_repository)
            .transpose()
            .map_err(VaultError::Invalid)?;
        let is_repo_host_aligned = canonical_repo.as_deref().is_some_and(|repo| {
            url::Url::parse(repo)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .is_some_and(|repo_host| is_git_host_affinity(api_host, &repo_host))
        });
        // Only permit repo-scoped credentials when the API host matches the repository host.
        let aligned_repo = is_repo_host_aligned
            .then_some(canonical_repo.as_deref())
            .flatten();
        let repo_recipient = aligned_repo
            .map(git_credential_recipient)
            .transpose()
            .map_err(VaultError::Invalid)?;
        let (revision, stored) = {
            let _guard = self.lock.lock().await;
            self.authorized_forge_api(
                access,
                credential_id,
                aligned_repo,
                repo_recipient.as_deref(),
                &host_recipients,
                profile_id,
            )
            .await?
        };
        let raw = self
            .resolve_stored_value(&stored, revision, || async {
                self.authorized_forge_api(
                    access,
                    credential_id,
                    aligned_repo,
                    repo_recipient.as_deref(),
                    &host_recipients,
                    profile_id,
                )
                .await
                .map(|(rev, _)| rev)
            })
            .await?;
        let token = if stored.policy().metadata.git.is_some() {
            match serde_json::from_str::<GitCredentialValue>(&raw)
                .map_err(|_| VaultError::Invalid("invalid Git credential JSON"))?
            {
                GitCredentialValue::HttpsToken { token, .. } => validate_token(&token)?,
                GitCredentialValue::SshKey { .. } => return Err(VaultError::Denied),
            }
        } else {
            validate_token(&raw)?
        };
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::LeaseRedeemed,
            target_kind: CredentialAuditTargetKind::Credential,
            target_id: credential_id.to_owned(),
            grant_id: None,
            session_id: None,
            detail: format!("purpose=git_hosting host={api_host}"),
        })
        .await?;
        Ok(token)
    }

    async fn authorized_forge_api(
        &self,
        access: Access,
        credential_id: &str,
        aligned_repo: Option<&str>,
        repo_recipient: Option<&str>,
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
            git.kind == GitCredentialKind::HttpsToken
                && aligned_repo.is_some_and(|repo| git.repository == repo)
        } else {
            is_git_hosting_delivery(meta, repo_recipient, host_recipients)
        };
        if !matches {
            return Err(VaultError::Denied);
        }
        Ok((revision, stored))
    }
}
