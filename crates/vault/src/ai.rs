use crate::{CredentialMetadata, Vault, VaultError};
use gatehouse_wire::{
    AiCredentialKind, CredentialPurpose, HarnessKind, ProviderConnection, ProviderProtocol,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Provider {
    kind: String,
    #[serde(default)]
    endpoints: Vec<ProviderConnection>,
}
impl Vault {
    pub(crate) async fn ensure_ai_binding(
        &self,
        metadata: &CredentialMetadata,
    ) -> Result<(), VaultError> {
        let Some(binding) = &metadata.ai else {
            return Ok(());
        };
        crate::validation::ensure_id(&binding.provider_id)?;
        let document = self
            .store
            .get("providers", &binding.provider_id)
            .await?
            .ok_or(VaultError::Invalid("AI provider does not exist"))?;
        let provider: Provider = serde_json::from_value(document.value)?;
        let supported = match binding.kind {
            AiCredentialKind::ApiKey => {
                matches!(
                    provider.kind.as_str(),
                    "anthropic_api" | "open_ai_api" | "gemini_api"
                )
            }
            AiCredentialKind::ClaudeSubscription => provider.kind == "claude_subscription",
            AiCredentialKind::CodexSubscription => provider.kind == "codex_subscription",
            AiCredentialKind::OpenCodeZen => provider.kind == "open_code_zen",
            AiCredentialKind::Bedrock => provider.kind == "bedrock",
        };
        if !supported {
            return Err(VaultError::Invalid(
                "AI credential type does not match provider",
            ));
        }
        let pairs = provider.delivery_pairs(binding.kind);
        if metadata.allowed_harnesses.is_empty()
            || metadata
                .allowed_harnesses
                .iter()
                .any(|h| !pairs.iter().any(|(harness, _)| harness == h))
            || metadata.allowed_environment_names.is_empty()
            || metadata
                .allowed_environment_names
                .iter()
                .any(|env| !pairs.iter().any(|(_, name)| name == env))
        {
            return Err(VaultError::Invalid(
                "AI credential harness or environment is incompatible with provider protocol",
            ));
        }
        if metadata.allowed_harnesses.iter().any(|harness| {
            !pairs.iter().any(|(candidate, env)| {
                candidate == harness
                    && metadata
                        .allowed_environment_names
                        .iter()
                        .any(|name| name == env)
            })
        }) {
            return Err(VaultError::Invalid(
                "each allowed harness requires its provider protocol's key environment",
            ));
        }
        let (purpose, recipient) = match binding.kind {
            AiCredentialKind::ClaudeSubscription => (CredentialPurpose::HarnessAuthFile, "claude"),
            AiCredentialKind::CodexSubscription => (CredentialPurpose::HarnessAuthFile, "codex"),
            _ => (CredentialPurpose::HarnessEnvironment, "provider"),
        };
        let has_primary = metadata
            .allowed_deliveries
            .iter()
            .any(|d| d.purpose == purpose && d.recipient == recipient);
        let all_valid = metadata.allowed_deliveries.iter().all(|d| {
            (d.purpose == purpose && d.recipient == recipient)
                || (purpose == CredentialPurpose::HarnessEnvironment
                    && d.purpose == CredentialPurpose::EgressInjection)
        });
        if !has_primary || !all_valid {
            return Err(VaultError::Invalid(
                "AI credential delivery must match its provider type",
            ));
        }
        Ok(())
    }

    pub(crate) async fn ensure_ai_lease(
        &self,
        metadata: &CredentialMetadata,
        lease: &gatehouse_wire::CredentialLease,
    ) -> Result<(), VaultError> {
        self.ensure_ai_session_binding(metadata, lease.session_id, lease.profile_id)
            .await
    }

    pub(crate) async fn ensure_ai_session_binding(
        &self,
        metadata: &CredentialMetadata,
        session_id: gatehouse_wire::SessionId,
        profile_id: gatehouse_wire::ProfileId,
    ) -> Result<(), VaultError> {
        let Some(ai) = &metadata.ai else {
            return Ok(());
        };
        let binding = self
            .store
            .get("session_providers", &session_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        if binding
            .value
            .get("provider_id")
            .and_then(serde_json::Value::as_str)
            != Some(ai.provider_id.as_str())
        {
            return Err(VaultError::Denied);
        }
        let account_id = binding
            .value
            .get("account_id")
            .and_then(serde_json::Value::as_str)
            .ok_or(VaultError::Denied)?;
        let account = self
            .store
            .get("provider_accounts", account_id)
            .await?
            .ok_or(VaultError::Denied)?;
        if account
            .value
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            || account
                .value
                .get("credential_id")
                .and_then(serde_json::Value::as_str)
                != Some(metadata.id.as_str())
            || account
                .value
                .get("provider_id")
                .and_then(serde_json::Value::as_str)
                != Some(ai.provider_id.as_str())
        {
            return Err(VaultError::Denied);
        }
        let profiles: Vec<gatehouse_wire::ProfileId> = serde_json::from_value(
            account
                .value
                .get("allowed_profiles")
                .cloned()
                .ok_or(VaultError::Denied)?,
        )?;
        if !profiles.contains(&profile_id) {
            return Err(VaultError::Denied);
        }
        let provider = self
            .store
            .get("providers", &ai.provider_id)
            .await?
            .ok_or(VaultError::Denied)?;
        if provider
            .value
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            return Err(VaultError::Denied);
        }
        Ok(())
    }

    /// Hold this guard through provider edits so credential imports cannot race endpoint changes.
    pub async fn provider_mutation_guard(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.lock.clone().lock_owned().await
    }
}
impl Provider {
    fn delivery_pairs(&self, kind: AiCredentialKind) -> Vec<(HarnessKind, &'static str)> {
        if kind == AiCredentialKind::ApiKey && self.kind == "gemini_api" {
            return vec![(HarnessKind::Antigravity, "GEMINI_API_KEY")];
        }
        match kind {
            AiCredentialKind::ClaudeSubscription => {
                vec![(HarnessKind::Claude, "HARNESS_AUTH_FILE")]
            }
            AiCredentialKind::CodexSubscription => vec![(HarnessKind::Codex, "HARNESS_AUTH_FILE")],
            AiCredentialKind::OpenCodeZen => vec![(HarnessKind::OpenCode, "OPENCODE_API_KEY")],
            AiCredentialKind::Bedrock => vec![(HarnessKind::Claude, "BEDROCK_CREDENTIALS")],
            AiCredentialKind::ApiKey => {
                let protocols = if self.endpoints.is_empty() {
                    if self.kind == "anthropic_api" {
                        vec![ProviderProtocol::AnthropicMessages]
                    } else {
                        vec![
                            ProviderProtocol::OpenAiResponses,
                            ProviderProtocol::OpenAiChatCompletions,
                        ]
                    }
                } else {
                    self.endpoints.iter().map(|e| e.protocol).collect()
                };
                protocols
                    .into_iter()
                    .flat_map(|protocol| {
                        HarnessKind::ALL
                            .into_iter()
                            .filter(move |h| protocol.is_harness_supported(*h))
                            .map(move |h| (h, protocol.environment_name()))
                    })
                    .collect()
            }
        }
    }
}
