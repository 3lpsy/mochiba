use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    Untrusted,
    OnRequest,
    OnFailure,
    Never,
    Auto,
    FullAccess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessOptions {
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_endpoint: Option<ProviderEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_bedrock: Option<crate::BedrockConfig>,
    #[serde(default)]
    pub runtime: crate::RuntimeConstraints,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_plan_requested: bool,
    pub approval_policy: ApprovalPolicy,
    #[serde(default)]
    pub allowed_approval_policies: std::collections::BTreeSet<ApprovalPolicy>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub additional_directories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_agent_id: Option<String>,
}

impl Default for HarnessOptions {
    fn default() -> Self {
        Self {
            provider_id: None,
            provider_endpoint: None,
            provider_bedrock: None,
            runtime: crate::RuntimeConstraints::default(),
            model: None,
            is_plan_requested: false,
            approval_policy: ApprovalPolicy::OnRequest,
            allowed_approval_policies: std::collections::BTreeSet::default(),
            max_turns: None,
            additional_directories: Vec::new(),
            acp_agent_id: None,
        }
    }
}

impl EnsureValid for HarnessOptions {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        if let Some(provider) = &self.provider_id {
            validation.text(provider, "provider_id", 128);
            validation.require(
                provider
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "provider_id",
                "invalid",
                "must be a provider identifier",
            );
        }
        if let Some(endpoint) = &self.provider_endpoint {
            validation.merge(endpoint.ensure_valid(), "provider_endpoint");
        }
        if let Some(bedrock) = &self.provider_bedrock {
            validation.merge(bedrock.ensure_valid(), "provider_bedrock");
        }
        validation.require(
            !(self.provider_endpoint.is_some() && self.provider_bedrock.is_some()),
            "provider_bedrock",
            "conflict",
            "cannot combine Bedrock routing with a custom provider endpoint",
        );
        validation.merge(self.runtime.ensure_valid(), "runtime");
        if let Some(model) = &self.model {
            validation.text(model, "model", 256);
        }
        if let Some(max_turns) = self.max_turns {
            validation.require(
                (1..=10_000).contains(&max_turns),
                "max_turns",
                "out_of_range",
                "must be between 1 and 10000",
            );
        }
        validation.require(
            self.additional_directories.len() <= 64,
            "additional_directories",
            "too_many",
            "must contain at most 64 directories",
        );
        for (index, directory) in self.additional_directories.iter().enumerate() {
            validation.text(
                directory,
                &format!("additional_directories[{index}]"),
                4_096,
            );
        }
        if let Some(agent_id) = &self.acp_agent_id {
            validation.require(
                crate::is_valid_acp_agent_id(agent_id),
                "acp_agent_id",
                "invalid",
                "must be a lowercase ASCII slug (1..=64 bytes)",
            );
        }
        validation.finish()
    }
}

/// Custom OpenAI-compatible routing. The worker connects under its runtime network policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderEndpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<crate::ProviderProtocol>,
    pub url: String,
    pub models: Vec<String>,
}
impl EnsureValid for ProviderEndpoint {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        let valid = self.url.len() <= 2048
            && !self.url.chars().any(char::is_control)
            && url::Url::parse(&self.url).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            });
        validation.require(
            valid,
            "url",
            "invalid_endpoint",
            "must be an HTTP(S) URL without credentials, query, or fragment",
        );
        validation.require(
            self.models.len() <= 1000,
            "models",
            "too_many",
            "too many models",
        );
        for model in &self.models {
            validation.text(model, "models", 256);
        }
        validation.finish()
    }
}
