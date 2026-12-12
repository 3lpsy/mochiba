use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::catalog::NetworkPolicyDefinition;
use super::egress::{EgressPlacement, EgressRule, HttpMethod, SshKeyPurpose};
use super::model::ServiceProtocol;
use super::validation::is_host_or_ip;
use crate::profile_secrets::is_valid_credential_slot;
use crate::validation::ValidationBuilder;
use crate::workspace_git_trust::is_ssh_username;
use crate::{EnsureValid, SessionId, ValidationErrors};

/// Enforcement outcome recorded for a live egress request or SSH signing operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressTrafficDecision {
    Allowed,
    Denied,
    Prompted,
    Injected,
    Scrubbed,
    PlaceholderLeakBlocked,
    GitSshSigned,
    GitSshDenied,
}

/// Telemetry event emitted by the egress engine for live session and global monitoring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressTrafficEvent {
    pub event_id: String,
    pub session_id: SessionId,
    pub timestamp_unix_ms: u64,
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub decision: EgressTrafficDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default)]
    pub bytes_sent: u64,
    #[serde(default)]
    pub bytes_received: u64,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_key_fingerprint: Option<String>,
    #[serde(default)]
    pub placement: EgressPlacement,
}

/// Dry-run input for evaluating an egress policy without opening upstream sockets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressSimulateRequest {
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<HttpMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_key_purpose: Option<SshKeyPurpose>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_ips: Vec<IpAddr>,
}

/// Dry-run policy simulation decision returned to the operator UI and API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressSimulateResult {
    pub decision: EgressTrafficDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub injected_slots: Vec<String>,
    #[serde(default)]
    pub requires_tls_interception: bool,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near_misses: Vec<String>,
}

/// Dry-run API envelope evaluating either a saved policy or an admin draft policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulatePolicyRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<NetworkPolicyDefinition>,
    pub request: EgressSimulateRequest,
}

/// Request to promote an observed traffic event into a persistent policy rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteTrafficRuleRequest {
    pub policy_id: String,
    pub rule: EgressRule,
    #[serde(default)]
    pub apply_to_session: bool,
}

/// Curated service preset surfaced by the API and egress builder UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressPresetSummary {
    pub id: String,
    pub label: String,
    pub category: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_slots: Vec<String>,
    pub rules: Vec<EgressRule>,
}

impl EnsureValid for EgressTrafficEvent {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.text(&self.event_id, "event_id", 128);
        v.merge(self.session_id.ensure_valid(), "session_id");
        v.require(
            self.timestamp_unix_ms > 0,
            "timestamp_unix_ms",
            "invalid",
            "must be positive",
        );
        v.require(
            is_host_or_ip(&self.host),
            "host",
            "invalid",
            "requires an IP or canonical lowercase DNS hostname",
        );
        v.require(self.port > 0, "port", "invalid", "must be positive");
        if let Some(method) = &self.method {
            v.require(
                !method.is_empty()
                    && method.len() <= 16
                    && method.bytes().all(|b| b.is_ascii_uppercase()),
                "method",
                "invalid",
                "must be an uppercase ASCII HTTP method",
            );
        }
        if let Some(path) = &self.path {
            v.require(
                path.starts_with('/') && path.len() <= 8192 && !path.chars().any(char::is_control),
                "path",
                "invalid",
                "must start with '/' and contain no control characters",
            );
        }
        if let Some(slot) = &self.credential_slot {
            v.require(
                is_valid_credential_slot(slot),
                "credential_slot",
                "invalid",
                "must match [a-z0-9_-]{1,64}",
            );
        }
        if let Some(reason) = &self.reason {
            v.bounded_text(reason, "reason", 512);
        }
        if let Some(user) = &self.ssh_user {
            v.require(
                is_ssh_username(user),
                "ssh_user",
                "invalid",
                "must be a valid SSH username",
            );
        }
        if let Some(fp) = &self.ssh_key_fingerprint {
            v.bounded_text(fp, "ssh_key_fingerprint", 256);
        }
        v.finish()
    }
}

impl EnsureValid for EgressSimulateRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            is_host_or_ip(&self.host),
            "host",
            "invalid",
            "requires an IP or canonical lowercase DNS hostname",
        );
        v.require(self.port > 0, "port", "invalid", "must be positive");
        if let Some(path) = &self.path {
            v.require(
                path.starts_with('/') && path.len() <= 8192 && !path.chars().any(char::is_control),
                "path",
                "invalid",
                "must start with '/' and contain no control characters",
            );
        }
        if let Some(user) = &self.ssh_user {
            v.require(
                is_ssh_username(user),
                "ssh_user",
                "invalid",
                "must be a valid SSH username",
            );
        }
        v.require(
            self.resolved_ips.len() <= 16,
            "resolved_ips",
            "too_many",
            "at most 16 resolved IPs",
        );
        v.finish()
    }
}

impl EnsureValid for PromoteTrafficRuleRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.text(&self.policy_id, "policy_id", 128);
        v.merge(self.rule.ensure_valid(), "rule");
        v.finish()
    }
}
