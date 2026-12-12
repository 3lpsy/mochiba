use crate::{Vault, VaultError, model::SecretPolicy};
use gatehouse_wire::{
    AiCredentialKind, AuthRefreshMetadata, CredentialPurpose, EnsureValid, HarnessKind,
};
use orch_runtime::SecretString;
use zeroize::Zeroize;

impl Vault {
    /// Decode UTF-8 auth bytes safely (zeroizing on failure) and persist a native auth refresh.
    pub async fn refresh_native_auth_bytes(
        &self,
        authenticated_orchestrator_id: &str,
        metadata: &AuthRefreshMetadata,
        refreshed_utf8: Vec<u8>,
    ) -> Result<u64, VaultError> {
        let raw = match String::from_utf8(refreshed_utf8) {
            Ok(raw) => raw,
            Err(error) => {
                let mut bytes = error.into_bytes();
                bytes.zeroize();
                return Err(VaultError::Invalid("invalid auth refresh encoding"));
            }
        };
        self.refresh_native_auth(
            authenticated_orchestrator_id,
            metadata,
            SecretString::new(raw),
        )
        .await
    }

    /// Persist a refreshed native subscription auth file from the session's authenticated machine.
    pub async fn refresh_native_auth(
        &self,
        authenticated_orchestrator_id: &str,
        metadata: &AuthRefreshMetadata,
        refreshed: SecretString,
    ) -> Result<u64, VaultError> {
        metadata
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid auth refresh request"))?;
        let (expected_recipient, expected_provider_kind, expected_ai_kind) = match metadata.harness
        {
            HarnessKind::Claude => (
                "claude",
                "claude_subscription",
                AiCredentialKind::ClaudeSubscription,
            ),
            HarnessKind::Codex => (
                "codex",
                "codex_subscription",
                AiCredentialKind::CodexSubscription,
            ),
            HarnessKind::OpenCode | HarnessKind::Antigravity | HarnessKind::Acp => {
                return Err(VaultError::Invalid("unsupported native auth harness"));
            }
        };
        orch_runtime::HarnessAuthFile {
            harness: metadata.harness,
            content: refreshed.clone(),
        }
        .ensure_valid()
        .map_err(|_| VaultError::Invalid("invalid native subscription auth JSON"))?;

        let _guard = self.lock.lock().await;
        let now = crate::state::now()?;
        let session = self
            .load_session_for_refresh(authenticated_orchestrator_id, metadata, expected_recipient)
            .await?;
        let profile_id = session.start.request.profile_id;
        let provider_id = self
            .verify_refresh_provider_binding(&session, metadata, expected_provider_kind, profile_id)
            .await?;
        self.verify_refresh_machine_profile_and_actor(
            authenticated_orchestrator_id,
            session.owner_id,
            profile_id,
            metadata.harness,
            now,
        )
        .await?;

        let (revision, stored) = self.load(&metadata.credential_id).await?;
        if stored.policy().source.is_some() {
            return Err(VaultError::Denied);
        }
        let meta = &stored.policy().metadata;
        if !meta.is_active
            || !meta.allowed_profiles.contains(&profile_id)
            || !meta.allowed_harnesses.contains(&metadata.harness)
            || !meta
                .allowed_environment_names
                .iter()
                .any(|name| name == "HARNESS_AUTH_FILE")
            || !meta.allowed_deliveries.iter().any(|delivery| {
                delivery.purpose == CredentialPurpose::HarnessAuthFile
                    && delivery.recipient == expected_recipient
            })
        {
            return Err(VaultError::Denied);
        }
        if let Some(ai) = &meta.ai
            && (ai.provider_id != provider_id || ai.kind != expected_ai_kind)
        {
            return Err(VaultError::Denied);
        }
        self.ensure_refresh_owner_can_use(stored.policy(), session.owner_id, now)
            .await?;
        super::validate_value(meta, &refreshed)?;
        if stored.policy().version != metadata.expected_version {
            return Err(VaultError::Conflict);
        }
        self.write_refreshed(revision, stored, &refreshed).await
    }

    /// Seals a refreshed value as the server's own write; an unchanged value writes nothing.
    async fn write_refreshed(
        &self,
        revision: u64,
        stored: crate::model::StoredCredential,
        refreshed: &SecretString,
    ) -> Result<u64, VaultError> {
        if self.decrypt(&stored)?.expose_secret() == refreshed.expose_secret() {
            return Ok(stored.policy().version);
        }
        let next_version = stored
            .policy()
            .version
            .checked_add(1)
            .ok_or(VaultError::Conflict)?;
        let updated = self.encrypt(
            SecretPolicy {
                version: next_version,
                value_version: Some(
                    stored
                        .policy()
                        .value_version()
                        .checked_add(1)
                        .ok_or(VaultError::Conflict)?,
                ),
                value_origin: Some(crate::ValueOrigin::Refresh),
                api_value_version: Some(stored.policy().api_value_version()),
                ..stored.into_policy()
            },
            refreshed,
        )?;
        self.save(Some(revision), updated)
            .await
            .map_err(|error| match error {
                VaultError::Store(gatehouse_store::StoreError::Conflict) => VaultError::Conflict,
                other => other,
            })?;
        Ok(next_version)
    }
}
