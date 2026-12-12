use crate::{EnsureValid, HarnessKind, ValidationErrors};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiCredentialKind {
    ApiKey,
    ClaudeSubscription,
    CodexSubscription,
    OpenCodeZen,
    Bedrock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiCredentialBinding {
    pub provider_id: String,
    pub kind: AiCredentialKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderProtocol {
    AnthropicMessages,
    OpenAiResponses,
    OpenAiChatCompletions,
}
impl ProviderProtocol {
    pub fn is_harness_supported(self, harness: HarnessKind) -> bool {
        matches!(
            (self, harness),
            (Self::AnthropicMessages, HarnessKind::Claude)
                | (Self::OpenAiResponses, HarnessKind::Codex)
                | (_, HarnessKind::OpenCode)
        )
    }
    pub fn environment_name(self) -> &'static str {
        match self {
            Self::AnthropicMessages => "ANTHROPIC_API_KEY",
            Self::OpenAiResponses | Self::OpenAiChatCompletions => "OPENAI_API_KEY",
        }
    }
    pub fn provider_id(self) -> &'static str {
        match self {
            Self::AnthropicMessages => "anthropic",
            Self::OpenAiResponses | Self::OpenAiChatCompletions => "openai",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConnection {
    pub protocol: ProviderProtocol,
    pub url: String,
}
impl EnsureValid for ProviderConnection {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        crate::ProviderEndpoint {
            url: self.url.clone(),
            models: vec![],
            protocol: Some(self.protocol),
        }
        .ensure_valid()
    }
}
