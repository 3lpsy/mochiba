use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::model::{DestinationPattern, ServiceProtocol};
use crate::{CredentialDeliveryMode, CredentialLease, PlaceholderFormat};

fn default_true() -> bool {
    true
}

/// Where egress enforcement and secret injection execute for a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressPlacement {
    #[default]
    Auto,
    Orchestrator,
    Gatehouse,
}

/// Controls telemetry verbosity for session egress events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressAuditMode {
    #[default]
    Standard,
    Verbose,
    DeniedOnly,
}

/// Protocol used to chain outbound traffic through an upstream proxy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamProxyKind {
    #[default]
    Http,
    Https,
    Socks5,
}

/// Optional upstream proxy chained after egress policy evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamProxyConfig {
    #[serde(default)]
    pub kind: UpstreamProxyKind,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypass_hosts: Vec<DestinationPattern>,
}

/// Supported HTTP request methods for L7 egress matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
    Options,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Options => "OPTIONS",
        }
    }
}

impl FromStr for HttpMethod {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_uppercase().as_str() {
            "GET" => Ok(Self::Get),
            "HEAD" => Ok(Self::Head),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "PATCH" => Ok(Self::Patch),
            "DELETE" => Ok(Self::Delete),
            "OPTIONS" => Ok(Self::Options),
            _ => Err("unsupported HTTP method"),
        }
    }
}

/// Canonical L7 HTTP path matcher evaluated after path normalization.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathPattern {
    Prefix { value: String },
    Glob { value: String },
    Exact { value: String },
}

/// Cryptographic key purpose enforced by the filtered SSH agent proxy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshKeyPurpose {
    #[default]
    SshAuth,
    GitSigning,
}

/// Policy matcher for filtered Git SSH proxying and ergonomic client config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitSshMatch {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_users: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub known_hosts: String,
    #[serde(default)]
    pub allow_unbound_host_key: bool,
    #[serde(default)]
    pub key_purpose: SshKeyPurpose,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub url_aliases: Vec<String>,
}

/// How an egress engine injects a resolved Vault secret into an outbound request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum InjectionPlacement {
    Header {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    Bearer,
    Basic {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        username: Option<String>,
    },
    QueryParam {
        name: String,
    },
    PlaceholderSwap {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        header: Option<String>,
        #[serde(default)]
        in_query: bool,
        #[serde(default)]
        in_body: bool,
    },
    HmacSha256 {
        header: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timestamp_header: Option<String>,
    },
    AwsSigV4 {
        service: String,
        region: String,
    },
    GitSshAgent,
}

/// Credential injection directive referencing a policy-agnostic credential slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectionSpec {
    pub credential_slot: String,
    pub placement: InjectionPlacement,
    #[serde(default)]
    pub placeholder_format: PlaceholderFormat,
    #[serde(default = "default_true")]
    pub scrub_response: bool,
}

/// Action taken when an outbound request matches an egress rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EgressAction {
    Allow,
    Deny,
    Prompt,
    InterceptAndInject { injections: Vec<InjectionSpec> },
}

/// Destination, protocol, L7 HTTP, and Git SSH predicates for an egress rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressMatch {
    pub destination: DestinationPattern,
    pub protocol: ServiceProtocol,
    pub ports: Vec<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<HttpMethod>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathPattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ssh: Option<GitSshMatch>,
}

/// Ordered L4/L7/Git-SSH egress policy rule; deny rules always evaluate before allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressRule {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub matcher: EgressMatch,
    pub action: EgressAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_ca_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_proxy: Option<UpstreamProxyConfig>,
}

/// Public binding from a policy credential slot to a session placeholder and optional lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedEgressBinding {
    pub credential_slot: String,
    pub credential_id: String,
    pub credential_version: u64,
    pub delivery: CredentialDeliveryMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_env: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<CredentialLease>,
}
