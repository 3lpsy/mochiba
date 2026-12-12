use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{ActorId, EnsureValid, HarnessKind, ProfileId, SessionId, ValidationErrors};

/// Public references only. Credential values never belong in assignment JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialLease {
    pub credential_id: String,
    pub version: u64,
    pub actor_id: ActorId,
    pub session_id: SessionId,
    pub orchestrator_id: String,
    pub profile_id: ProfileId,
    pub harness: HarnessKind,
    pub environment_name: String,
    pub purpose: CredentialPurpose,
    pub recipient: String,
    pub expires_at_unix_seconds: u64,
}

impl EnsureValid for CredentialLease {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        for (field, value) in [
            ("credential_id", self.credential_id.as_str()),
            ("orchestrator_id", self.orchestrator_id.as_str()),
        ] {
            validation.text(value, field, 128);
            validation.require(
                value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                field,
                "invalid",
                "must be an ASCII identifier",
            );
        }
        validation.text(&self.recipient, "recipient", 512);
        validation.require(
            self.recipient
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-/".contains(&b)),
            "recipient",
            "invalid",
            "must be an ASCII service identifier",
        );
        validation.merge(self.actor_id.ensure_valid(), "actor_id");
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.merge(self.profile_id.ensure_valid(), "profile_id");
        validation.require(self.version > 0, "version", "invalid", "must be positive");
        validation.require(
            self.expires_at_unix_seconds > 0,
            "expires_at_unix_seconds",
            "invalid",
            "must be positive",
        );
        let mut bytes = self.environment_name.bytes();
        let valid = bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
        validation.require(
            valid && self.environment_name.len() <= 256,
            "environment_name",
            "invalid",
            "must be a portable environment identifier",
        );
        validation.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "snake_case")]
pub enum CredentialOwner {
    Server,
    User(ActorId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "snake_case")]
pub enum CredentialSubject {
    User(ActorId),
    Team(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialPurpose {
    HarnessEnvironment,
    HarnessAuthFile,
    RegistryPull,
    AssetFetch,
    Tunnel,
    AccountObserver,
    McpServer,
    GitHosting,
    Notification,
    EgressInjection,
    GitSshProxy,
}

/// Format of the opaque placeholder injected into a credentialless session environment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceholderFormat {
    #[default]
    Opaque,
    AnthropicApiKey,
    OpenAiApiKey,
    BearerToken,
    AwsAccessKey,
}

impl PlaceholderFormat {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Opaque => "mochiba_ph_",
            Self::AnthropicApiKey => "sk-ant-mochiba-",
            Self::OpenAiApiKey => "sk-proj-mochiba-",
            Self::BearerToken => "mochiba_tok_",
            Self::AwsAccessKey => "AKIAMOCHIBA",
        }
    }
}

/// Controls how a profile or provider secret is delivered to a supervised session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CredentialDeliveryMode {
    #[default]
    DirectEnv,
    DirectAuthFile,
    EgressInjected {
        #[serde(default)]
        placeholder_format: PlaceholderFormat,
    },
    SshProxy,
}

/// Authenticated worker metadata for persisting a refreshed native subscription auth file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthRefreshMetadata {
    pub session_id: SessionId,
    pub credential_id: String,
    pub expected_version: u64,
    pub harness: HarnessKind,
}

impl EnsureValid for AuthRefreshMetadata {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.text(&self.credential_id, "credential_id", 128);
        validation.require(
            self.credential_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "credential_id",
            "invalid",
            "must be an ASCII identifier",
        );
        validation.require(
            self.expected_version > 0,
            "expected_version",
            "invalid",
            "must be positive",
        );
        validation.require(
            matches!(self.harness, HarnessKind::Claude | HarnessKind::Codex),
            "harness",
            "unsupported",
            "native auth refresh supports only Claude and Codex",
        );
        validation.finish()
    }
}
