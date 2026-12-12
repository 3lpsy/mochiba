use gatehouse_wire::EgressPresetSummary;
use serde::{Deserialize, Serialize};

use super::rules::preset_rules;

/// Curated first-party egress presets offered in the policy builder and API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressPreset {
    AnthropicApi,
    OpenAiApi,
    GeminiApi,
    AwsBedrock,
    GitHubApi,
    GitHubSsh,
    GitLabApiSsh,
    ForgejoSsh,
    NpmRegistry,
    CratesIo,
    PyPi,
    DockerHub,
}

impl EgressPreset {
    pub const ALL: &'static [Self] = &[
        Self::AnthropicApi,
        Self::OpenAiApi,
        Self::GeminiApi,
        Self::AwsBedrock,
        Self::GitHubApi,
        Self::GitHubSsh,
        Self::GitLabApiSsh,
        Self::ForgejoSsh,
        Self::NpmRegistry,
        Self::CratesIo,
        Self::PyPi,
        Self::DockerHub,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::AnthropicApi => "anthropic_api",
            Self::OpenAiApi => "openai_api",
            Self::GeminiApi => "gemini_api",
            Self::AwsBedrock => "aws_bedrock",
            Self::GitHubApi => "github_api",
            Self::GitHubSsh => "github_ssh",
            Self::GitLabApiSsh => "gitlab_api_ssh",
            Self::ForgejoSsh => "forgejo_ssh",
            Self::NpmRegistry => "npm_registry",
            Self::CratesIo => "crates_io",
            Self::PyPi => "pypi",
            Self::DockerHub => "docker_hub",
        }
    }

    pub fn summary(self) -> EgressPresetSummary {
        let (label, category, description, slots) = match self {
            Self::AnthropicApi => (
                "Anthropic API",
                "AI Providers",
                "Injects x-api-key for api.anthropic.com requests.",
                vec!["anthropic_api".to_owned()],
            ),
            Self::OpenAiApi => (
                "OpenAI API",
                "AI Providers",
                "Injects Bearer token for api.openai.com requests.",
                vec!["openai_api".to_owned()],
            ),
            Self::GeminiApi => (
                "Gemini API",
                "AI Providers",
                "Injects x-goog-api-key for generativelanguage.googleapis.com.",
                vec!["gemini_api".to_owned()],
            ),
            Self::AwsBedrock => (
                "AWS Bedrock",
                "AI Providers",
                "Signs region-scoped Bedrock runtime requests with SigV4.",
                vec!["aws_bedrock".to_owned()],
            ),
            Self::GitHubApi => (
                "GitHub API & HTTPS Git",
                "Source Control",
                "Injects Bearer token for GitHub API and Git HTTPS.",
                vec!["github_token".to_owned()],
            ),
            Self::GitHubSsh => (
                "GitHub Git SSH",
                "Source Control",
                "Filtered SSH agent proxy for github.com.",
                vec!["github_ssh".to_owned()],
            ),
            Self::GitLabApiSsh => (
                "GitLab API & Git SSH",
                "Source Control",
                "PRIVATE-TOKEN header on gitlab.com /api/v4/ and filtered SSH agent.",
                vec!["gitlab_token".to_owned(), "gitlab_ssh".to_owned()],
            ),
            Self::ForgejoSsh => (
                "Forgejo API & Git SSH",
                "Source Control",
                "Token header on Forgejo /api/v1/ and filtered SSH agent for self-hosted Forgejo.",
                vec!["forgejo_token".to_owned(), "forgejo_ssh".to_owned()],
            ),
            Self::NpmRegistry => (
                "npm Registry",
                "Packages",
                "Read-only access to registry.npmjs.org.",
                Vec::new(),
            ),
            Self::CratesIo => (
                "crates.io",
                "Packages",
                "Read-only access to crates.io and index.crates.io.",
                Vec::new(),
            ),
            Self::PyPi => (
                "PyPI",
                "Packages",
                "Read-only access to pypi.org and files.pythonhosted.org.",
                Vec::new(),
            ),
            Self::DockerHub => (
                "Docker / GHCR / OCI",
                "Containers",
                "Pull-only access to Docker Hub and GHCR v2 endpoints.",
                Vec::new(),
            ),
        };
        EgressPresetSummary {
            id: self.id().to_owned(),
            label: label.to_owned(),
            category: category.to_owned(),
            description: description.to_owned(),
            credential_slots: slots,
            rules: preset_rules(self),
        }
    }
}
