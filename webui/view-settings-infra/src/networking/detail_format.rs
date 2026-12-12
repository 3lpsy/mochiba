//! Formatting helpers for the `PolicyDetail` inspector and structured rule table.

use std::collections::BTreeSet;

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressAuditMode, EgressRule, NetworkPolicyDefinition,
    PathPattern, ServiceProtocol, TlsInspection, UpstreamProxyKind,
};

use super::crypto::pem_ca_fingerprints;
use super::model::{RuleDraft, mode_label, protocol_name};
use super::simulator::effective_placement_label;

/// Structured row rendered inside `PolicyDetail`'s ordered rules table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PolicyDetailRuleRow {
    pub order: usize,
    pub label: String,
    pub enabled: bool,
    pub action_label: &'static str,
    pub action_class: &'static str,
    pub protocol: &'static str,
    pub destination: String,
    pub methods_paths: String,
    pub slots: String,
}

fn audit_mode_label(mode: EgressAuditMode) -> &'static str {
    match mode {
        EgressAuditMode::Standard => "Standard",
        EgressAuditMode::Verbose => "Verbose",
        EgressAuditMode::DeniedOnly => "Denied only",
    }
}

fn proxy_kind_label(kind: UpstreamProxyKind) -> &'static str {
    match kind {
        UpstreamProxyKind::Http => "HTTP",
        UpstreamProxyKind::Https => "HTTPS",
        UpstreamProxyKind::Socks5 => "SOCKS5",
    }
}

fn format_destination(dest: &DestinationPattern) -> String {
    match dest {
        DestinationPattern::Host { name } => name.clone(),
        DestinationPattern::Subdomains { suffix } => format!("*.{suffix}"),
        DestinationPattern::Ip { address } => address.to_string(),
        DestinationPattern::Cidr { address, prefix } => format!("{address}/{prefix}"),
    }
}

fn format_path_pattern(pattern: &PathPattern) -> String {
    match pattern {
        PathPattern::Prefix { value } => format!("{value}*"),
        PathPattern::Glob { value } => value.clone(),
        PathPattern::Exact { value } => format!("={value}"),
    }
}

fn protocol_display(proto: ServiceProtocol) -> &'static str {
    match proto {
        ServiceProtocol::Https => "HTTPS",
        ServiceProtocol::Http => "HTTP",
        ServiceProtocol::Wss => "WSS",
        ServiceProtocol::Ws => "WS",
        ServiceProtocol::GitSsh => "Git SSH",
        ServiceProtocol::Socks5 => "SOCKS5",
        ServiceProtocol::Tcp => "TCP",
    }
}

/// Builds structured table rows for `PolicyDetail`'s ordered egress rules.
pub(super) fn policy_detail_rule_rows(
    policy: &NetworkPolicyDefinition,
) -> Vec<PolicyDetailRuleRow> {
    policy
        .rules
        .iter()
        .enumerate()
        .map(|(idx, rule)| format_rule_row(idx + 1, rule))
        .collect()
}

fn format_rule_row(order: usize, rule: &EgressRule) -> PolicyDetailRuleRow {
    let dest = format_destination(&rule.matcher.destination);
    let ports = rule
        .matcher
        .ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let destination = if ports.is_empty() {
        dest
    } else {
        format!("{dest}:{ports}")
    };
    let methods = if rule.matcher.methods.is_empty() {
        String::new()
    } else {
        rule.matcher
            .methods
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join("/")
    };
    let paths = rule
        .matcher
        .paths
        .iter()
        .map(format_path_pattern)
        .collect::<Vec<_>>()
        .join(", ");
    let methods_paths = match (methods.is_empty(), paths.is_empty()) {
        (true, true) => {
            if let Some(git) = &rule.matcher.git_ssh {
                format!("users: {}", git.allowed_users.join(","))
            } else {
                "*".into()
            }
        }
        (false, true) => methods,
        (true, false) => paths,
        (false, false) => format!("{methods} · {paths}"),
    };
    let (action_label, action_class, slots) = match &rule.action {
        EgressAction::Allow => ("Allowed", "verdict-allowed", String::new()),
        EgressAction::Deny => ("Denied", "verdict-denied", String::new()),
        EgressAction::Prompt => ("Prompted", "verdict-prompted", String::new()),
        EgressAction::InterceptAndInject { injections } => {
            let (lbl, cls) = if rule.matcher.protocol == ServiceProtocol::GitSsh {
                ("Git SSH", "verdict-git-ssh")
            } else {
                ("Injected", "verdict-injected")
            };
            let list = injections
                .iter()
                .map(|s| format!("slot:{}", s.credential_slot))
                .collect::<Vec<_>>()
                .join(", ");
            (lbl, cls, list)
        }
    };
    let label = if rule.label.trim().is_empty() {
        rule.id.clone()
    } else {
        rule.label.clone()
    };
    PolicyDetailRuleRow {
        order,
        label,
        enabled: rule.enabled,
        action_label,
        action_class,
        protocol: protocol_display(rule.matcher.protocol),
        destination,
        methods_paths,
        slots,
    }
}

/// Builds the complete label/value metadata rows rendered in `PolicyDetail`.
#[allow(clippy::too_many_lines)]
pub(super) fn policy_detail_fields(
    policy: &NetworkPolicyDefinition,
    revision: u64,
) -> Vec<(String, String)> {
    let bound_slots: Vec<String> = policy
        .rules
        .iter()
        .filter_map(|r| match &r.action {
            EgressAction::InterceptAndInject { injections } => Some(
                injections
                    .iter()
                    .map(|s| s.credential_slot.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .chain(
            policy
                .upstream_proxy
                .as_ref()
                .and_then(|p| p.credential_slot.clone()),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let extract_ip = |dest: &DestinationPattern| match dest {
        DestinationPattern::Ip { address } => Some(address.to_string()),
        DestinationPattern::Cidr { address, prefix } => Some(format!("{address}/{prefix}")),
        _ => None,
    };
    let allowed_ips: Vec<String> = policy
        .allow
        .iter()
        .map(|r| &r.destination)
        .chain(
            policy
                .rules
                .iter()
                .filter(|r| r.enabled && !matches!(r.action, EgressAction::Deny))
                .map(|r| &r.matcher.destination),
        )
        .filter_map(extract_ip)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let denied_ips: Vec<String> = policy
        .deny
        .iter()
        .map(|r| &r.destination)
        .chain(
            policy
                .rules
                .iter()
                .filter(|r| r.enabled && matches!(r.action, EgressAction::Deny))
                .map(|r| &r.matcher.destination),
        )
        .filter_map(extract_ip)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let ca_fps: Vec<String> = policy
        .upstream_ca_pems
        .iter()
        .chain(
            policy
                .rules
                .iter()
                .filter_map(|r| r.upstream_ca_pem.as_ref()),
        )
        .flat_map(|pem| pem_ca_fingerprints(pem))
        .collect();

    let upstream_proxy = policy.upstream_proxy.as_ref().map_or_else(
        || "Direct (no upstream proxy)".to_owned(),
        |proxy| {
            let slot = proxy
                .credential_slot
                .as_deref()
                .map_or_else(String::new, |s| format!(" · slot:{s}"));
            let bypass = if proxy.bypass_hosts.is_empty() {
                String::new()
            } else {
                format!(
                    " · bypass: {}",
                    proxy
                        .bypass_hosts
                        .iter()
                        .map(format_destination)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            format!(
                "{} {}:{}{slot}{bypass}",
                proxy_kind_label(proxy.kind),
                proxy.host,
                proxy.port
            )
        },
    );

    let protocols_summary = format!(
        "SOCKS5: {} · WebSockets: {}",
        if policy.socks5_enabled {
            "Enabled"
        } else {
            "Disabled"
        },
        if policy.websocket_enabled {
            "Enabled"
        } else {
            "Disabled"
        }
    );

    let fmt_legacy = |rules: &[gatehouse_wire::NetworkRule]| {
        rules
            .iter()
            .map(|r| {
                let d = RuleDraft::from_rule(r);
                format!(
                    "{} · {} · {}",
                    d.destination,
                    protocol_name(d.protocol),
                    d.ports
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut rows = vec![
        (
            "Status".into(),
            if policy.enabled {
                "Enabled"
            } else {
                "Disabled"
            }
            .into(),
        ),
        ("Revision".into(), revision.to_string()),
        ("Mode".into(), mode_label(policy.mode).into()),
        (
            "Egress placement".into(),
            effective_placement_label(policy.placement).into(),
        ),
        (
            "TLS inspection".into(),
            if policy.tls == TlsInspection::Intercept {
                "Intercept HTTPS (L7 + credential injection)"
            } else {
                "Passthrough"
            }
            .into(),
        ),
        ("Protocols".into(), protocols_summary),
        (
            "Audit telemetry".into(),
            audit_mode_label(policy.audit_mode).into(),
        ),
        ("Upstream proxy".into(), upstream_proxy),
        (
            "Allowed IPs / CIDRs".into(),
            if allowed_ips.is_empty() {
                "None (private ranges blocked)".into()
            } else {
                allowed_ips.join(", ")
            },
        ),
    ];
    if !denied_ips.is_empty() {
        rows.push(("Denied IPs / CIDRs".into(), denied_ips.join(", ")));
    }
    rows.extend([
        (
            "Bound credential slots".into(),
            if bound_slots.is_empty() {
                "None".into()
            } else {
                bound_slots.join(", ")
            },
        ),
        (
            "Upstream CA SHA-256".into(),
            if ca_fps.is_empty() {
                "System WebPKI roots".into()
            } else {
                ca_fps.join("\n")
            },
        ),
        ("Legacy allow rules".into(), fmt_legacy(&policy.allow)),
        ("Legacy deny rules".into(), fmt_legacy(&policy.deny)),
    ]);
    rows
}
