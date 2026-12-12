use super::{Provider, ProviderKind};
use gatehouse_wire::{AiCredentialKind, HarnessKind, ProviderProtocol};
use mochiba_state::ServerError;

impl Provider {
    pub(crate) fn is_harness_supported(&self, harness: HarnessKind) -> bool {
        if self.endpoints.is_empty() {
            self.kind.is_harness_supported(harness)
        } else {
            self.endpoints
                .iter()
                .any(|endpoint| endpoint.protocol.is_harness_supported(harness))
        }
    }
    pub(crate) fn protocol_for(&self, harness: HarnessKind) -> Option<ProviderProtocol> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.protocol.is_harness_supported(harness))
            .map(|endpoint| endpoint.protocol)
    }
    pub(crate) fn environment_for(&self, harness: HarnessKind) -> Option<&'static str> {
        self.protocol_for(harness)
            .map(ProviderProtocol::environment_name)
            .or_else(|| self.kind.environment_name())
    }
    pub(crate) fn provider_id_for(&self, harness: HarnessKind) -> &'static str {
        if harness == HarnessKind::OpenCode
            && (!self.endpoints.is_empty() || self.endpoint.is_some())
        {
            return "gatehouse";
        }
        self.protocol_for(harness)
            .map_or_else(|| self.kind.opencode_id(), ProviderProtocol::provider_id)
    }
    pub(crate) fn endpoint_for(
        &self,
        harness: HarnessKind,
    ) -> Option<gatehouse_wire::ProviderEndpoint> {
        let explicit = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.protocol.is_harness_supported(harness));
        let url = explicit
            .map(|endpoint| &endpoint.url)
            .or(self.endpoint.as_ref())?;
        Some(gatehouse_wire::ProviderEndpoint {
            protocol: explicit.map(|endpoint| endpoint.protocol),
            url: url.clone(),
            models: self.models.iter().map(|model| model.id.clone()).collect(),
        })
    }
    pub fn ensure_credential(
        &self,
        metadata: &gatehouse_vault::CredentialMetadata,
        is_legacy_allowed: bool,
    ) -> Result<(), ServerError> {
        match &metadata.ai {
            Some(binding) => {
                if binding.provider_id != self.id
                    || !matches!(
                        (binding.kind, self.kind),
                        (
                            AiCredentialKind::ApiKey,
                            ProviderKind::AnthropicApi
                                | ProviderKind::OpenAiApi
                                | ProviderKind::GeminiApi
                        ) | (
                            AiCredentialKind::ClaudeSubscription,
                            ProviderKind::ClaudeSubscription
                        ) | (
                            AiCredentialKind::CodexSubscription,
                            ProviderKind::CodexSubscription
                        ) | (AiCredentialKind::OpenCodeZen, ProviderKind::OpenCodeZen)
                            | (AiCredentialKind::Bedrock, ProviderKind::Bedrock)
                    )
                {
                    return Err(ServerError::Invalid);
                }
            }
            None if is_legacy_allowed => (),
            None => return Err(ServerError::Invalid),
        }
        Ok(())
    }
}
