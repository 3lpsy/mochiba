use std::collections::BTreeSet;

use super::model::{
    DestinationPattern, NetworkPolicy, NetworkRule, ServiceGrant, SessionNetworkConfig,
};
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors, ensure_ca_pem};

pub(crate) fn is_hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

pub(crate) fn is_host_or_ip(value: &str) -> bool {
    value.parse::<std::net::IpAddr>().is_ok() || is_hostname(value)
}

pub(super) fn ensure_destination_pattern(
    validation: &mut ValidationBuilder,
    destination: &DestinationPattern,
    field: &str,
) {
    match destination {
        DestinationPattern::Host { name } | DestinationPattern::Subdomains { suffix: name } => {
            validation.require(
                is_hostname(name) && name.parse::<std::net::IpAddr>().is_err(),
                field,
                "invalid",
                "requires a canonical lowercase DNS hostname",
            );
        }
        DestinationPattern::Cidr { address, prefix } => validation.require(
            *prefix <= if address.is_ipv4() { 32 } else { 128 },
            "prefix",
            "invalid",
            "invalid IP prefix",
        ),
        DestinationPattern::Ip { .. } => {}
    }
}

impl EnsureValid for NetworkRule {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.require(
            !self.ports.is_empty()
                && self.ports.len() <= 128
                && self.ports.iter().all(|port| *port != 0),
            "ports",
            "invalid",
            "requires 1 to 128 nonzero ports",
        );
        ensure_destination_pattern(&mut validation, &self.destination, "destination");
        validation.finish()
    }
}

impl EnsureValid for NetworkPolicy {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.id, "id", 128);
        validation.require(self.revision > 0, "revision", "invalid", "must be positive");
        validation.require(
            self.allow.len() + self.deny.len() + self.rules.len() <= 1024,
            "rules",
            "too_many",
            "at most 1024 rules",
        );
        for rule in self.allow.iter().chain(&self.deny) {
            validation.merge(rule.ensure_valid(), "rules");
        }
        let mut seen_rule_ids = BTreeSet::new();
        for (index, rule) in self.rules.iter().enumerate() {
            validation.merge(rule.ensure_valid(), &format!("egress_rules[{index}]"));
            validation.require(
                seen_rule_ids.insert(rule.id.as_str()),
                &format!("egress_rules[{index}].id"),
                "duplicate",
                "rule ids must be unique within a policy",
            );
        }
        if let Some(proxy) = &self.upstream_proxy {
            validation.merge(proxy.ensure_valid(), "upstream_proxy");
        }
        validation.require(
            self.upstream_ca_pems.len() <= 16,
            "upstream_ca_pems",
            "too_many",
            "at most 16 upstream CA bundles",
        );
        for (index, ca_pem) in self.upstream_ca_pems.iter().enumerate() {
            validation.merge(ensure_ca_pem(ca_pem), &format!("upstream_ca_pems[{index}]"));
        }
        validation.finish()
    }
}

impl EnsureValid for ServiceGrant {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.id, "id", 128);
        validation.text(&self.policy_id, "policy_id", 128);
        validation.merge(self.owner_id.ensure_valid(), "owner_id");
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.require(
            self.policy_revision > 0,
            "policy_revision",
            "invalid",
            "must be positive",
        );
        validation.require(self.port > 0, "port", "invalid", "must be positive");
        validation.require(
            self.expires_at_unix_ms > 0,
            "expires_at_unix_ms",
            "invalid",
            "must be positive",
        );
        validation.require(
            is_host_or_ip(&self.host),
            "host",
            "invalid",
            "requires an IP or canonical lowercase DNS hostname",
        );
        validation.finish()
    }
}

impl EnsureValid for SessionNetworkConfig {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.policy.ensure_valid(), "policy");
        if let Some(label) = &self.policy_label {
            validation.require(
                !label.trim().is_empty()
                    && label.len() <= 256
                    && !label.chars().any(char::is_control),
                "policy_label",
                "invalid",
                "must be non-empty, at most 256 bytes, and free of control characters",
            );
        }
        validation.require(
            self.grants.len() <= 64,
            "grants",
            "too_many",
            "at most 64 grants",
        );
        for (index, grant) in self.grants.iter().enumerate() {
            validation.merge(grant.ensure_valid(), &format!("grants[{index}]"));
            validation.require(
                grant.policy_id == self.policy.id && grant.policy_revision == self.policy.revision,
                &format!("grants[{index}]"),
                "policy_mismatch",
                "grant must match policy id and revision",
            );
        }
        if let Some(timeout) = self.prompt_timeout_seconds {
            validation.require(
                (5..=300).contains(&timeout),
                "prompt_timeout_seconds",
                "out_of_range",
                "must be between 5 and 300 seconds",
            );
        }
        if let Some(ca_pem) = &self.gatehouse_session_ca_pem {
            validation.merge(ensure_ca_pem(ca_pem), "gatehouse_session_ca_pem");
        }
        validation.require(
            self.egress_bindings.len() <= 128,
            "egress_bindings",
            "too_many",
            "at most 128 egress bindings",
        );
        let mut seen_slots = BTreeSet::new();
        for (index, binding) in self.egress_bindings.iter().enumerate() {
            validation.merge(binding.ensure_valid(), &format!("egress_bindings[{index}]"));
            validation.require(
                seen_slots.insert(binding.credential_slot.as_str()),
                &format!("egress_bindings[{index}].credential_slot"),
                "duplicate",
                "credential slots must be unique per session",
            );
        }
        validation.finish()
    }
}
