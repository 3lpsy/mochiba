use crate::{
    Access, Vault, VaultError,
    audit::AuditEntry,
    model::{SecretPolicy, StoredCredential},
};
use gatehouse_wire::{
    ActorId, CredentialAuditAction, CredentialAuditTargetKind, CredentialPurpose, EnsureValid,
    SessionId,
};
use zeroize::Zeroizing;

impl Vault {
    /// Resolves a secret in-process for Tier 2 Gatehouse egress enforcement without issuing a lease.
    pub async fn resolve_egress_secret(
        &self,
        session_id: SessionId,
        actor_id: ActorId,
        credential_id: &str,
        expected_purpose: CredentialPurpose,
        expected_recipient: &str,
    ) -> Result<Zeroizing<String>, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        session_id
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid session ID"))?;
        actor_id
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid actor ID"))?;
        if !matches!(
            expected_purpose,
            CredentialPurpose::EgressInjection | CredentialPurpose::GitSshProxy
        ) {
            return Err(VaultError::Denied);
        }
        let stored = {
            let _guard = self.lock.lock().await;
            self.authorized_egress(
                session_id,
                actor_id,
                credential_id,
                expected_purpose,
                expected_recipient,
            )
            .await?
        };
        let value = match &stored.policy().source {
            None => self.decrypt(&stored)?,
            Some(alias) => {
                let value = self.resolve_external(&stored, alias).await?;
                let _guard = self.lock.lock().await;
                self.authorized_egress(
                    session_id,
                    actor_id,
                    credential_id,
                    expected_purpose,
                    expected_recipient,
                )
                .await?;
                value
            }
        };
        let _ = self
            .record_audit(AuditEntry {
                actor_user_id: actor_id,
                action: CredentialAuditAction::LeaseRedeemed,
                target_kind: CredentialAuditTargetKind::Credential,
                target_id: credential_id.to_owned(),
                grant_id: None,
                session_id: Some(session_id),
                detail: format!(
                    "credential={credential_id} version={} mode=gatehouse_egress",
                    stored.policy().version
                ),
            })
            .await;
        Ok(Zeroizing::new(value.expose_secret().to_owned()))
    }

    /// Exports only the SSH public key line for a `GitSshProxy` credential; never exposes private bytes.
    pub async fn resolve_ssh_public_key(
        &self,
        access: Access,
        credential_id: &str,
    ) -> Result<String, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        let stored = {
            let _guard = self.lock.lock().await;
            self.user(access.actor_id).await?;
            let (_, stored) = self.load(credential_id).await?;
            self.ensure_use(access, stored.policy()).await?;
            if !stored
                .policy()
                .metadata
                .allowed_deliveries
                .iter()
                .any(|d| d.purpose == CredentialPurpose::GitSshProxy)
            {
                return Err(VaultError::Denied);
            }
            stored
        };
        let value = match &stored.policy().source {
            None => self.decrypt(&stored)?,
            Some(alias) => self.resolve_external(&stored, alias).await?,
        };
        crate::ssh_key::extract_public_key_line(&stored.policy().metadata, value.expose_secret())
    }

    /// Returns true if a Bedrock credential holds a `BearerToken` rather than `StaticKeys`.
    pub async fn is_bedrock_bearer_token(
        &self,
        access: Access,
        credential_id: &str,
    ) -> Result<bool, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        let stored = {
            let _guard = self.lock.lock().await;
            self.user(access.actor_id).await?;
            let (_, stored) = self.load(credential_id).await?;
            self.ensure_use(access, stored.policy()).await?;
            stored
        };
        let value = match &stored.policy().source {
            None => self.decrypt(&stored)?,
            Some(alias) => self.resolve_external(&stored, alias).await?,
        };
        Ok(matches!(
            orch_runtime::BedrockCredential::parse(&value),
            Ok(orch_runtime::BedrockCredential::BearerToken(_))
        ))
    }

    /// Returns true if `credential_id` is still authorized for `session_id` (actor/profile/harness/active).
    pub async fn is_credential_authorized_for_session(
        &self,
        session_id: SessionId,
        actor_id: ActorId,
        credential_id: &str,
    ) -> Result<bool, VaultError> {
        let _guard = self.lock.lock().await;
        let now = crate::state::now()?;
        let Ok((scope, facts)) = self.session_facts(session_id, actor_id, now, true).await else {
            return Ok(false);
        };
        if !facts.is_actor_active
            || !facts.is_profile_use_allowed
            || !facts.is_workspace_use_allowed
        {
            return Ok(false);
        }
        let Ok((_, stored)) = self.load(credential_id).await else {
            return Ok(false);
        };
        let policy = stored.policy();
        let metadata = &policy.metadata;
        if !metadata.is_active
            || !metadata.allowed_profiles.contains(&scope.profile_id)
            || !metadata.allowed_harnesses.contains(&scope.harness)
        {
            return Ok(false);
        }
        if self
            .ensure_use(
                Access {
                    actor_id,
                    is_admin: false,
                },
                policy,
            )
            .await
            .is_err()
        {
            return Ok(false);
        }
        if metadata.ai.is_some()
            && self
                .ensure_ai_session_binding(metadata, session_id, scope.profile_id)
                .await
                .is_err()
        {
            return Ok(false);
        }
        Ok(true)
    }

    async fn authorized_egress(
        &self,
        session_id: SessionId,
        actor_id: ActorId,
        credential_id: &str,
        expected_purpose: CredentialPurpose,
        expected_recipient: &str,
    ) -> Result<StoredCredential, VaultError> {
        let now = crate::state::now()?;
        let (scope, facts) = self.session_facts(session_id, actor_id, now, false).await?;
        if !facts.is_actor_active
            || !facts.is_profile_use_allowed
            || !facts.is_workspace_use_allowed
        {
            return Err(VaultError::Denied);
        }
        let (_, stored) = self.load(credential_id).await?;
        let policy = stored.policy();
        let metadata = &policy.metadata;
        if !metadata.is_active
            || !metadata.allowed_profiles.contains(&scope.profile_id)
            || !metadata.allowed_harnesses.contains(&scope.harness)
        {
            return Err(VaultError::Denied);
        }
        self.ensure_use(
            Access {
                actor_id,
                is_admin: false,
            },
            policy,
        )
        .await?;
        if !self
            .is_egress_delivery_allowed(
                policy,
                session_id,
                scope.profile_id,
                expected_purpose,
                expected_recipient,
            )
            .await?
        {
            return Err(VaultError::Denied);
        }
        Ok(stored)
    }

    async fn is_egress_delivery_allowed(
        &self,
        policy: &SecretPolicy,
        session_id: SessionId,
        profile_id: gatehouse_wire::ProfileId,
        expected_purpose: CredentialPurpose,
        expected_recipient: &str,
    ) -> Result<bool, VaultError> {
        let deliveries = &policy.metadata.allowed_deliveries;
        match expected_purpose {
            CredentialPurpose::GitSshProxy => Ok(deliveries.iter().any(|d| {
                d.purpose == CredentialPurpose::GitSshProxy && d.recipient == expected_recipient
            })),
            CredentialPurpose::EgressInjection => {
                // Always enforce AI provider/account enablement whenever an AI credential is resolved.
                if policy.metadata.ai.is_some() {
                    self.ensure_ai_session_binding(&policy.metadata, session_id, profile_id)
                        .await?;
                }
                if deliveries.iter().any(|d| {
                    d.purpose == CredentialPurpose::EgressInjection
                        && (d.recipient == expected_recipient || d.recipient == "egress:*")
                }) {
                    return Ok(true);
                }
                if policy.metadata.ai.is_some()
                    && expected_recipient.starts_with("egress:")
                    && deliveries.iter().any(|d| {
                        d.purpose == CredentialPurpose::HarnessEnvironment
                            && d.recipient == "provider"
                    })
                {
                    return Ok(true);
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}
