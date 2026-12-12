use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    CredentialDeliveryMode, EnsureValid, HarnessKind, ValidationErrors,
    validation::ValidationBuilder,
};

const RESERVED_ENVIRONMENT_NAMES: &[&str] = &[
    "HOME",
    "PATH",
    "HARNESS_AUTH_FILE",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "GEMINI_API_KEY",
    "OPENCODE_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "ANTHROPIC_BASE_URL",
    "OPENAI_BASE_URL",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "OPENCODE_SERVER_PASSWORD",
    "OPENCODE_SERVER_USERNAME",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "BEDROCK_CREDENTIALS",
    "AWS_BEARER_TOKEN_BEDROCK",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_PROFILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CONFIG_FILE",
    "ANTHROPIC_BEDROCK_BASE_URL",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "DENO_CERT",
    "AWS_CA_BUNDLE",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

/// Returns true for canonical lowercase ASCII egress credential slot identifiers.
pub fn is_valid_credential_slot(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
}

/// Profile bindings select environment or egress-injected secrets; authorization stays in the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSecretBinding {
    pub credential_id: String,
    #[serde(default)]
    pub environment_name: String,
    pub harnesses: BTreeSet<HarnessKind>,
    #[serde(default)]
    pub delivery: CredentialDeliveryMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_slot: Option<String>,
}

impl EnsureValid for ProfileSecretBinding {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.credential_id, "credential_id", 128);
        validation.require(
            self.credential_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)),
            "credential_id",
            "invalid",
            "must be an ASCII identifier",
        );

        let requires_slot = matches!(
            self.delivery,
            CredentialDeliveryMode::SshProxy | CredentialDeliveryMode::EgressInjected { .. }
        );
        if self.environment_name.is_empty() {
            validation.require(
                requires_slot,
                "environment_name",
                "invalid",
                "must be a portable environment identifier",
            );
        } else {
            let mut bytes = self.environment_name.bytes();
            validation.require(
                self.environment_name.len() <= 256
                    && bytes
                        .next()
                        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                    && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
                "environment_name",
                "invalid",
                "must be a portable environment identifier",
            );
            validation.require(
                !RESERVED_ENVIRONMENT_NAMES.contains(&self.environment_name.as_str()),
                "environment_name",
                "reserved",
                "is managed by the runtime or AI account",
            );
        }

        if requires_slot {
            validation.require(
                self.credential_slot.is_some(),
                "credential_slot",
                "required",
                "required for egress_injected and ssh_proxy deliveries",
            );
        }

        if let Some(slot) = &self.credential_slot {
            validation.require(
                is_valid_credential_slot(slot),
                "credential_slot",
                "invalid",
                "must match [a-z0-9_-]{1,64}",
            );
        }

        validation.require(
            !self.harnesses.is_empty(),
            "harnesses",
            "required",
            "choose at least one harness",
        );
        validation.finish()
    }
}
