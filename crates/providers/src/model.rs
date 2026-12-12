use gatehouse_wire::{CredentialOwner, HarnessKind, ProfileId};
use mochiba_state::ServerError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    AnthropicApi,
    OpenAiApi,
    GeminiApi,
    OpenCodeZen,
    ClaudeSubscription,
    CodexSubscription,
    Bedrock,
}
impl ProviderKind {
    pub fn opencode_id(self) -> &'static str {
        match self {
            Self::AnthropicApi | Self::ClaudeSubscription => "anthropic",
            Self::OpenAiApi | Self::CodexSubscription => "openai",
            Self::GeminiApi => "google",
            Self::OpenCodeZen => "opencode",
            Self::Bedrock => "amazon-bedrock",
        }
    }
    pub fn delivery(self) -> Option<(gatehouse_wire::CredentialPurpose, &'static str)> {
        match self {
            Self::ClaudeSubscription => {
                Some((gatehouse_wire::CredentialPurpose::HarnessAuthFile, "claude"))
            }
            Self::CodexSubscription => {
                Some((gatehouse_wire::CredentialPurpose::HarnessAuthFile, "codex"))
            }
            _ => Some((
                gatehouse_wire::CredentialPurpose::HarnessEnvironment,
                "provider",
            )),
        }
    }
    pub fn environment_name(self) -> Option<&'static str> {
        match self {
            Self::AnthropicApi => Some("ANTHROPIC_API_KEY"),
            Self::OpenAiApi => Some("OPENAI_API_KEY"),
            Self::GeminiApi => Some("GEMINI_API_KEY"),
            Self::OpenCodeZen => Some("OPENCODE_API_KEY"),
            Self::ClaudeSubscription | Self::CodexSubscription => Some("HARNESS_AUTH_FILE"),
            Self::Bedrock => Some("BEDROCK_CREDENTIALS"),
        }
    }
    pub fn is_harness_supported(self, harness: HarnessKind) -> bool {
        match self {
            Self::AnthropicApi => matches!(harness, HarnessKind::Claude | HarnessKind::OpenCode),
            Self::OpenAiApi => matches!(harness, HarnessKind::Codex | HarnessKind::OpenCode),
            Self::GeminiApi => harness == HarnessKind::Antigravity,
            Self::OpenCodeZen => harness == HarnessKind::OpenCode,
            Self::ClaudeSubscription | Self::Bedrock => harness == HarnessKind::Claude,
            Self::CodexSubscription => harness == HarnessKind::Codex,
        }
    }
    /// Subscription-backed accounts are tracked separately from API-priced token estimates.
    pub fn is_subscription(self) -> bool {
        matches!(self, Self::ClaudeSubscription | Self::CodexSubscription)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderModel {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    #[serde(default)]
    pub endpoints: Vec<gatehouse_wire::ProviderConnection>,
    pub id: String,
    pub label: String,
    pub kind: ProviderKind,
    pub enabled: bool,
    pub models: Vec<ProviderModel>,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bedrock: Option<gatehouse_wire::BedrockConfig>,
}
impl Provider {
    pub(crate) fn canonical_model<'a>(&self, model: &'a str) -> &'a str {
        let namespace = if !self.endpoints.is_empty() || self.endpoint.is_some() {
            "gatehouse"
        } else {
            self.kind.opencode_id()
        };
        model
            .strip_prefix(&format!("{namespace}/"))
            .unwrap_or(model)
    }
    pub(crate) fn model_for_harness(
        &self,
        harness: HarnessKind,
        model: &str,
    ) -> Result<String, ServerError> {
        let canonical = self.canonical_model(model);
        if canonical.is_empty() {
            return Err(ServerError::Invalid);
        }
        Ok(if harness == HarnessKind::OpenCode {
            format!("{}/{canonical}", self.provider_id_for(harness))
        } else {
            canonical.to_owned()
        })
    }
    pub(crate) fn ensure_valid(&self) -> Result<(), ServerError> {
        use gatehouse_wire::EnsureValid;
        if self.endpoints.len() > 3
            || (!self.endpoints.is_empty()
                && (self.endpoint.is_some()
                    || !matches!(
                        self.kind,
                        ProviderKind::AnthropicApi | ProviderKind::OpenAiApi
                    )))
        {
            return Err(ServerError::Invalid);
        }
        let mut protocols = std::collections::BTreeSet::new();
        for endpoint in &self.endpoints {
            endpoint.ensure_valid().map_err(|_| ServerError::Invalid)?;
            if !protocols.insert(endpoint.protocol) {
                return Err(ServerError::Invalid);
            }
        }
        if let Some(url) = &self.endpoint {
            if self.kind != ProviderKind::OpenAiApi {
                return Err(ServerError::Invalid);
            }
            gatehouse_wire::ProviderEndpoint {
                protocol: None,
                url: url.clone(),
                models: vec![],
            }
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        }
        if self.kind == ProviderKind::Bedrock {
            self.bedrock
                .as_ref()
                .ok_or(ServerError::Invalid)?
                .ensure_valid()
                .map_err(|_| ServerError::Invalid)?;
        } else if self.bedrock.is_some() {
            return Err(ServerError::Invalid);
        }
        mochiba_state::service::ensure_name(&self.id)?;
        text(&self.label, 128)?;
        if self.models.len() > 1000 {
            return Err(ServerError::Invalid);
        }
        let mut unique = std::collections::BTreeSet::new();
        for model in &self.models {
            text(&model.id, 256)?;
            text(&model.label, 256)?;
            if !unique.insert(&model.id) {
                return Err(ServerError::Invalid);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderAccount {
    pub id: String,
    pub label: String,
    pub provider_id: String,
    pub owner: CredentialOwner,
    pub enabled: bool,
    pub credential_id: String,
    pub allowed_profiles: Vec<ProfileId>,
}
impl ProviderAccount {
    pub fn ensure_valid(&self) -> Result<(), ServerError> {
        use gatehouse_wire::EnsureValid;
        mochiba_state::service::ensure_name(&self.id)?;
        mochiba_state::service::ensure_name(&self.provider_id)?;
        mochiba_state::service::ensure_name(&self.credential_id)?;
        text(&self.label, 128)?;
        if let CredentialOwner::User(id) = self.owner {
            id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        }
        if self.allowed_profiles.is_empty() || self.allowed_profiles.len() > 256 {
            return Err(ServerError::Invalid);
        }
        let mut unique = std::collections::BTreeSet::new();
        for id in &self.allowed_profiles {
            id.ensure_valid().map_err(|_| ServerError::Invalid)?;
            if !unique.insert(id) {
                return Err(ServerError::Invalid);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProvider {
    pub account_id: String,
    pub account_revision: u64,
    pub provider_id: String,
    pub provider_revision: u64,
    /// Snapshot of the account label at session launch to preserve historical attribution.
    #[serde(default)]
    pub account_label: Option<String>,
    /// Snapshot of the provider kind at session launch to distinguish API vs subscription usage.
    #[serde(default)]
    pub provider_kind: Option<ProviderKind>,
}

fn text(value: &str, limit: usize) -> Result<(), ServerError> {
    if value.trim().is_empty() || value.len() > limit || value.chars().any(char::is_control) {
        return Err(ServerError::Invalid);
    }
    Ok(())
}
