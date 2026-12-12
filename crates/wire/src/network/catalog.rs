use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::egress::{EgressAuditMode, EgressPlacement, EgressRule, UpstreamProxyConfig};
use super::{NetworkPolicy, NetworkPolicyMode, NetworkRule, ServiceProtocol};
use crate::ProfileId;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TlsInspection {
    #[default]
    Passthrough,
    Intercept,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkPolicyDefinition {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    #[serde(default)]
    pub mode: NetworkPolicyMode,
    pub allow: Vec<NetworkRule>,
    pub deny: Vec<NetworkRule>,
    #[serde(default)]
    pub tls: TlsInspection,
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

impl NetworkPolicyDefinition {
    pub fn is_tls_interception_required(&self) -> bool {
        super::model::is_tls_interception_required_parts(self.tls, &self.rules)
    }

    pub fn resolve(&self, revision: u64) -> NetworkPolicy {
        NetworkPolicy {
            id: self.id.clone(),
            revision,
            mode: self.mode,
            tls: self.tls,
            allow: self.allow.clone(),
            deny: self.deny.clone(),
            rules: self.rules.clone(),
            placement: self.placement,
            socks5_enabled: self.socks5_enabled,
            websocket_enabled: self.websocket_enabled,
            upstream_proxy: self.upstream_proxy.clone(),
            audit_mode: self.audit_mode,
            upstream_ca_pems: self.upstream_ca_pems.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelRoute {
    #[default]
    Orchestrator,
    Gatehouse,
}

/// A fixed service destination. Runtime clients cannot supply a replacement host or port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TunnelDefinition {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    pub route: TunnelRoute,
    pub policy_id: String,
    pub policy_revision: u64,
    pub allowed_profiles: BTreeSet<ProfileId>,
}
