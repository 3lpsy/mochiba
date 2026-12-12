use super::egress::{EgressMatch, EgressRule, GitSshMatch, PathPattern, UpstreamProxyConfig};
use super::validation::{ensure_destination_pattern, is_host_or_ip};
use crate::profile_secrets::is_valid_credential_slot;
use crate::validation::ValidationBuilder;
use crate::workspace_git_trust::is_ssh_username;
use crate::{EnsureValid, ValidationErrors, ensure_ca_pem};

fn is_valid_rule_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn is_valid_egress_known_hosts(value: &str) -> bool {
    if value.is_empty()
        || value.len() > crate::MAX_GIT_TRUST_BYTES
        || value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return false;
    }
    let mut count = 0usize;
    for raw in value.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        count += 1;
        if count > crate::MAX_SSH_KNOWN_HOSTS_LINES {
            return false;
        }
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            return false;
        };
        let hosts = if first == "@cert-authority" {
            let Some(host_col) = parts.next() else {
                return false;
            };
            host_col
        } else if first.starts_with('@') {
            return false;
        } else {
            first
        };
        let (Some(key_type), Some(blob)) = (parts.next(), parts.next()) else {
            return false;
        };
        let valid_hosts = !hosts.is_empty()
            && hosts.len() <= 1024
            && !hosts.starts_with('-')
            && !hosts.contains(['*', '?', '!'])
            && hosts.split(',').all(|token| !token.trim().is_empty());
        let valid_blob = blob.len() >= 16
            && blob.len() <= 16_384
            && blob
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
        if !valid_hosts
            || !matches!(key_type, "ssh-ed25519" | "ssh-rsa" | "ecdsa-sha2-nistp256")
            || !valid_blob
        {
            return false;
        }
    }
    count > 0
}

impl EnsureValid for PathPattern {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let value = match self {
            Self::Prefix { value } | Self::Glob { value } | Self::Exact { value } => value,
        };
        let mut v = ValidationBuilder::default();
        v.require(
            value.starts_with('/')
                && value.len() <= 2048
                && !value.chars().any(char::is_control)
                && !value.contains(['\\', ';', '?', '#']),
            "value",
            "invalid",
            "must be a canonical '/' path without ';', query, fragment, backslash, or control chars",
        );
        if let Self::Glob { value } = self {
            let wildcard_stars = value.split('/').filter(|seg| *seg == "**").count();
            v.require(
                wildcard_stars <= 4,
                "value",
                "too_many_wildcards",
                "at most 4 '**' glob segments are allowed",
            );
        }
        v.finish()
    }
}

impl EnsureValid for GitSshMatch {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            self.allowed_users.len() <= 32,
            "allowed_users",
            "too_many",
            "at most 32 allowed SSH users",
        );
        for (i, user) in self.allowed_users.iter().enumerate() {
            v.require(
                is_ssh_username(user),
                &format!("allowed_users[{i}]"),
                "invalid",
                "must be a valid SSH username",
            );
        }
        if !self.known_hosts.is_empty() {
            v.require(
                is_valid_egress_known_hosts(&self.known_hosts),
                "known_hosts",
                "invalid",
                "must contain valid OpenSSH known_hosts or @cert-authority lines",
            );
        }
        v.require(
            self.url_aliases.len() <= 32,
            "url_aliases",
            "too_many",
            "at most 32 URL aliases",
        );
        for (i, alias) in self.url_aliases.iter().enumerate() {
            v.require(
                !alias.trim().is_empty()
                    && alias.len() <= 256
                    && !alias.chars().any(char::is_control),
                &format!("url_aliases[{i}]"),
                "invalid",
                "must be a bounded non-empty alias without control characters",
            );
        }
        v.finish()
    }
}

impl EnsureValid for UpstreamProxyConfig {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            is_host_or_ip(&self.host),
            "host",
            "invalid",
            "requires an IP or canonical lowercase DNS hostname",
        );
        v.require(self.port > 0, "port", "invalid", "must be positive");
        if let Some(slot) = &self.credential_slot {
            v.require(
                is_valid_credential_slot(slot),
                "credential_slot",
                "invalid",
                "must match [a-z0-9_-]{1,64}",
            );
        }
        v.require(
            self.bypass_hosts.len() <= 128,
            "bypass_hosts",
            "too_many",
            "at most 128 bypass destinations",
        );
        for (i, pattern) in self.bypass_hosts.iter().enumerate() {
            ensure_destination_pattern(&mut v, pattern, &format!("bypass_hosts[{i}]"));
        }
        v.finish()
    }
}

impl EnsureValid for EgressMatch {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        ensure_destination_pattern(&mut v, &self.destination, "destination");
        v.require(
            !self.ports.is_empty()
                && self.ports.len() <= 128
                && self.ports.iter().all(|port| *port != 0),
            "ports",
            "invalid",
            "requires 1 to 128 nonzero ports",
        );
        v.require(
            self.methods.len() <= 16,
            "methods",
            "too_many",
            "at most 16 HTTP methods",
        );
        v.require(
            self.paths.len() <= 64,
            "paths",
            "too_many",
            "at most 64 path patterns",
        );
        for (i, path) in self.paths.iter().enumerate() {
            v.merge(path.ensure_valid(), &format!("paths[{i}]"));
        }
        if let Some(git_ssh) = &self.git_ssh {
            v.merge(git_ssh.ensure_valid(), "git_ssh");
        }
        v.finish()
    }
}

impl EnsureValid for EgressRule {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            is_valid_rule_id(&self.id),
            "id",
            "invalid",
            "must be a non-empty ASCII rule identifier",
        );
        v.require(
            self.label.len() <= 256 && !self.label.chars().any(char::is_control),
            "label",
            "invalid",
            "must be at most 256 bytes without control characters",
        );
        v.merge(self.matcher.ensure_valid(), "matcher");
        if let super::egress::EgressAction::InterceptAndInject { injections } = &self.action {
            v.require(
                !injections.is_empty() && injections.len() <= 16,
                "action.injections",
                "invalid",
                "requires 1 to 16 injection directives",
            );
            let proto = self.matcher.protocol;
            v.require(
                !matches!(
                    proto,
                    super::model::ServiceProtocol::Tcp | super::model::ServiceProtocol::Socks5
                ),
                "action",
                "invalid_protocol",
                "intercept_and_inject is not supported on raw tcp or socks5 rules",
            );
            for (i, spec) in injections.iter().enumerate() {
                v.merge(spec.ensure_valid(), &format!("action.injections[{i}]"));
                let is_git_ssh_placement = matches!(
                    spec.placement,
                    super::egress::InjectionPlacement::GitSshAgent
                );
                let compat = if proto == super::model::ServiceProtocol::GitSsh {
                    is_git_ssh_placement
                } else {
                    !is_git_ssh_placement
                };
                v.require(
                    compat,
                    &format!("action.injections[{i}].placement"),
                    "protocol_mismatch",
                    "injection placement must match the rule protocol",
                );
            }
        }
        if let Some(ca_pem) = &self.upstream_ca_pem {
            v.merge(ensure_ca_pem(ca_pem), "upstream_ca_pem");
        }
        if let Some(proxy) = &self.upstream_proxy {
            v.merge(proxy.ensure_valid(), "upstream_proxy");
        }
        v.finish()
    }
}
