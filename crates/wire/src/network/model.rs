use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::egress::{
    EgressAction, EgressAuditMode, EgressPlacement, EgressRule, ResolvedEgressBinding,
    UpstreamProxyConfig,
};
use super::{TlsInspection, TunnelRoute};
use crate::{ActorId, SessionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceProtocol {
    Tcp,
    Http,
    Https,
    Ws,
    Wss,
    Socks5,
    GitSsh,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicyMode {
    #[default]
    DefaultDeny,
    DefaultAllow,
    Prompt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPromptOutcome {
    AllowOnce,
    AllowSession,
    Deny,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DestinationPattern {
    Host { name: String },
    Subdomains { suffix: String },
    Ip { address: IpAddr },
    Cidr { address: IpAddr, prefix: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkRule {
    pub destination: DestinationPattern,
    pub protocol: ServiceProtocol,
    pub ports: Vec<u16>,
}

/// Deny rules always take precedence. Mode determines unmatched public destination behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkPolicy {
    pub id: String,
    pub revision: u64,
    #[serde(default)]
    pub mode: NetworkPolicyMode,
    #[serde(default)]
    pub tls: TlsInspection,
    pub allow: Vec<NetworkRule>,
    pub deny: Vec<NetworkRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<EgressRule>,
    #[serde(default)]
    pub placement: EgressPlacement,
    #[serde(default)]
    pub socks5_enabled: bool,
    #[serde(default)]
    pub websocket_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_proxy: Option<UpstreamProxyConfig>,
    #[serde(default)]
    pub audit_mode: EgressAuditMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstream_ca_pems: Vec<String>,
}

impl NetworkPolicy {
    /// Returns true when TLS interception is needed for HTTPS/WSS inspection or injection.
    pub fn is_tls_interception_required(&self) -> bool {
        is_tls_interception_required_parts(self.tls, &self.rules)
    }
}

pub(super) fn is_tls_interception_required_parts(tls: TlsInspection, rules: &[EgressRule]) -> bool {
    tls == TlsInspection::Intercept
        || rules.iter().any(|rule| {
            rule.enabled
                && matches!(
                    rule.matcher.protocol,
                    ServiceProtocol::Https | ServiceProtocol::Wss
                )
                && (matches!(rule.action, EgressAction::InterceptAndInject { .. })
                    || !rule.matcher.paths.is_empty()
                    || !rule.matcher.methods.is_empty())
        })
}

/// Installed only by the control plane. Callers select a grant, never its destination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceGrant {
    pub id: String,
    pub owner_id: ActorId,
    pub session_id: SessionId,
    pub policy_id: String,
    pub policy_revision: u64,
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    #[serde(default)]
    pub route: TunnelRoute,
    pub expires_at_unix_ms: u64,
}

/// Control-plane resolved network enforcement bundle dispatched to the orchestrator on start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNetworkConfig {
    pub policy: NetworkPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<ServiceGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_timeout_seconds: Option<u32>,
    #[serde(default)]
    pub placement: EgressPlacement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gatehouse_session_ca_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub egress_bindings: Vec<ResolvedEgressBinding>,
}
