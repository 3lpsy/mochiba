//! Client-side dry-run egress policy simulator and shadowed-rule detector.

use std::collections::BTreeMap;

use gatehouse_wire::{
    EgressAction, EgressPlacement, EgressRule, EgressSimulateRequest, EgressSimulateResult,
    EgressTrafficDecision, NetworkPolicyDefinition, NetworkPolicyMode, ServiceProtocol,
    TlsInspection,
};

use super::probe::canonicalize_probe_path;
use super::simulator_match::{
    is_default_ip_set_permitted, is_destination_match, is_egress_rule_match, is_legacy_rule_match,
    is_path_match, is_rule_shadowed_by,
};

fn rule_display_name(rule: &EgressRule) -> &str {
    if rule.label.trim().is_empty() {
        rule.id.as_str()
    } else {
        rule.label.as_str()
    }
}

/// Detects rules shadowed by an earlier rule or by any global Deny rule.
pub fn detect_shadowed_rules(rules: &[EgressRule]) -> BTreeMap<String, String> {
    let mut warnings = BTreeMap::new();
    for (idx, rule) in rules.iter().enumerate() {
        if !rule.enabled {
            continue;
        }
        let target_is_deny = matches!(rule.action, EgressAction::Deny);
        if !target_is_deny {
            // Deny rules always evaluate first globally, regardless of array position.
            if let Some(deny) = rules.iter().enumerate().find_map(|(d_idx, candidate)| {
                (d_idx != idx
                    && candidate.enabled
                    && matches!(candidate.action, EgressAction::Deny)
                    && is_rule_shadowed_by(rule, candidate))
                .then_some(candidate)
            }) {
                let name = rule_display_name(deny);
                warnings.insert(
                    rule.id.clone(),
                    format!("Shadowed by global deny rule '{name}'."),
                );
                continue;
            }
        }
        for earlier in &rules[..idx] {
            if earlier.enabled && is_rule_shadowed_by(rule, earlier) {
                let name = rule_display_name(earlier);
                warnings.insert(
                    rule.id.clone(),
                    format!("Shadowed by earlier rule '{name}'."),
                );
                break;
            }
        }
    }
    warnings
}

/// Evaluates an unsaved `NetworkPolicyDefinition` locally with Global Deny-Before-Allow semantics.
pub fn simulate_policy_locally(
    policy: &NetworkPolicyDefinition,
    req: &EgressSimulateRequest,
) -> EgressSimulateResult {
    let canonical_path = match &req.path {
        Some(raw) => match canonicalize_probe_path(raw) {
            Ok(p) => Some(p),
            Err(reason) => {
                return EgressSimulateResult {
                    decision: EgressTrafficDecision::Denied,
                    matched_rule_id: None,
                    matched_rule_label: None,
                    canonical_path: None,
                    injected_slots: Vec::new(),
                    requires_tls_interception: false,
                    reason: reason.to_owned(),
                    near_misses: Vec::new(),
                };
            }
        },
        None => None,
    };
    let is_tls_proto = matches!(req.protocol, ServiceProtocol::Https | ServiceProtocol::Wss);

    for legacy in &policy.deny {
        if is_legacy_rule_match(legacy, &req.host, req.port, req.protocol, &req.resolved_ips) {
            return denied_result(
                Some("legacy-deny".into()),
                Some("Legacy deny rule".into()),
                canonical_path,
                false,
                "Blocked by legacy deny rule (deny always takes precedence).",
                req.protocol,
                Vec::new(),
            );
        }
    }
    for rule in policy
        .rules
        .iter()
        .filter(|r| r.enabled && matches!(r.action, EgressAction::Deny))
    {
        if is_egress_rule_match(rule, req, canonical_path.as_deref(), true) {
            return denied_result(
                Some(rule.id.clone()),
                (!rule.label.is_empty()).then(|| rule.label.clone()),
                canonical_path,
                is_tls_proto
                    && (!rule.matcher.paths.is_empty() || !rule.matcher.methods.is_empty()),
                "Blocked by ordered deny rule (deny evaluated before allow).",
                req.protocol,
                Vec::new(),
            );
        }
    }

    for rule in policy
        .rules
        .iter()
        .filter(|r| r.enabled && !matches!(r.action, EgressAction::Deny))
    {
        if is_egress_rule_match(rule, req, canonical_path.as_deref(), false) {
            return matched_non_deny_result(policy, rule, req.protocol, canonical_path);
        }
    }

    for legacy in &policy.allow {
        if is_legacy_rule_match(legacy, &req.host, req.port, req.protocol, &req.resolved_ips) {
            return EgressSimulateResult {
                decision: EgressTrafficDecision::Allowed,
                matched_rule_id: Some("legacy-allow".into()),
                matched_rule_label: Some("Legacy allow rule".into()),
                canonical_path,
                injected_slots: Vec::new(),
                requires_tls_interception: is_tls_proto && policy.tls == TlsInspection::Intercept,
                reason: "Allowed by legacy allow rule.".into(),
                near_misses: Vec::new(),
            };
        }
    }

    let near_misses = collect_near_misses(&policy.rules, req, canonical_path.as_deref());
    default_policy_outcome(policy, req, canonical_path, is_tls_proto, near_misses)
}

fn default_policy_outcome(
    policy: &NetworkPolicyDefinition,
    req: &EgressSimulateRequest,
    canonical_path: Option<String>,
    is_tls_proto: bool,
    near_misses: Vec<String>,
) -> EgressSimulateResult {
    if !is_default_ip_set_permitted(policy, &req.host, &req.resolved_ips, req.port, req.protocol) {
        return denied_result(
            None,
            None,
            canonical_path,
            false,
            "Blocked private, loopback, or link-local IP address (SSRF guard).",
            req.protocol,
            near_misses,
        );
    }

    let (decision, reason) = match policy.mode {
        NetworkPolicyMode::DefaultDeny => (
            if req.protocol == ServiceProtocol::GitSsh {
                EgressTrafficDecision::GitSshDenied
            } else {
                EgressTrafficDecision::Denied
            },
            "Unmatched destination blocked by Default Deny policy.",
        ),
        NetworkPolicyMode::DefaultAllow => (
            EgressTrafficDecision::Allowed,
            "Unmatched public destination allowed by Default Allow policy.",
        ),
        NetworkPolicyMode::Prompt => (
            EgressTrafficDecision::Prompted,
            "Unmatched public destination prompts session user.",
        ),
    };
    EgressSimulateResult {
        decision,
        matched_rule_id: None,
        matched_rule_label: None,
        canonical_path,
        injected_slots: Vec::new(),
        requires_tls_interception: is_tls_proto && policy.tls == TlsInspection::Intercept,
        reason: reason.to_owned(),
        near_misses,
    }
}

fn collect_near_misses(
    rules: &[EgressRule],
    req: &EgressSimulateRequest,
    canonical_path: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    for rule in rules {
        if !rule.enabled || matches!(rule.action, EgressAction::Deny) {
            continue;
        }
        if !is_destination_match(&rule.matcher.destination, &req.host, &req.resolved_ips) {
            continue;
        }
        let name = rule_display_name(rule);
        if rule.matcher.protocol != req.protocol {
            out.push(format!(
                "Skipped '{name}': protocol {:?} != rule protocol {:?}.",
                req.protocol, rule.matcher.protocol
            ));
        } else if !rule.matcher.ports.contains(&req.port) {
            out.push(format!(
                "Skipped '{name}': port {} not in {:?}.",
                req.port, rule.matcher.ports
            ));
        } else if !rule.matcher.methods.is_empty()
            && req
                .method
                .is_none_or(|m| !rule.matcher.methods.contains(&m))
        {
            let allowed: Vec<&str> = rule.matcher.methods.iter().map(|m| m.as_str()).collect();
            let got = req.method.map_or("none", |m| m.as_str());
            out.push(format!(
                "Skipped '{name}': method {got} not in [{}].",
                allowed.join(", ")
            ));
        } else if !rule.matcher.paths.is_empty() {
            let matched = canonical_path.is_some_and(|p| {
                rule.matcher
                    .paths
                    .iter()
                    .any(|pat| is_path_match(pat, p, false))
            });
            if !matched {
                let got = canonical_path.unwrap_or("(no path)");
                out.push(format!(
                    "Skipped '{name}': path '{got}' did not match allowed path patterns."
                ));
            }
        } else if let Some(git) = &rule.matcher.git_ssh {
            if !git.allowed_users.is_empty()
                && req
                    .ssh_user
                    .as_deref()
                    .is_none_or(|u| !git.allowed_users.iter().any(|a| a == u))
            {
                let got = req.ssh_user.as_deref().unwrap_or("none");
                out.push(format!(
                    "Skipped '{name}': SSH user '{got}' not in [{}].",
                    git.allowed_users.join(", ")
                ));
            } else if let Some(purpose) = req.ssh_key_purpose
                && purpose != git.key_purpose
            {
                out.push(format!(
                    "Skipped '{name}': SSH key purpose {purpose:?} != {:?}.",
                    git.key_purpose
                ));
            }
        }
        if out.len() >= 6 {
            break;
        }
    }
    out
}

fn denied_result(
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    canonical_path: Option<String>,
    requires_tls_interception: bool,
    reason: &str,
    protocol: ServiceProtocol,
    near_misses: Vec<String>,
) -> EgressSimulateResult {
    EgressSimulateResult {
        decision: if protocol == ServiceProtocol::GitSsh {
            EgressTrafficDecision::GitSshDenied
        } else {
            EgressTrafficDecision::Denied
        },
        matched_rule_id,
        matched_rule_label,
        canonical_path,
        injected_slots: Vec::new(),
        requires_tls_interception,
        reason: reason.to_owned(),
        near_misses,
    }
}

fn matched_non_deny_result(
    policy: &NetworkPolicyDefinition,
    rule: &EgressRule,
    protocol: ServiceProtocol,
    canonical_path: Option<String>,
) -> EgressSimulateResult {
    let is_tls_proto = matches!(protocol, ServiceProtocol::Https | ServiceProtocol::Wss);
    let (decision, injected_slots, needs_tls, reason) = match &rule.action {
        EgressAction::Allow => (
            if protocol == ServiceProtocol::GitSsh {
                EgressTrafficDecision::GitSshSigned
            } else {
                EgressTrafficDecision::Allowed
            },
            Vec::new(),
            is_tls_proto && (!rule.matcher.paths.is_empty() || !rule.matcher.methods.is_empty()),
            "Matched ordered allow rule.",
        ),
        EgressAction::Prompt => (
            EgressTrafficDecision::Prompted,
            Vec::new(),
            is_tls_proto && (!rule.matcher.paths.is_empty() || !rule.matcher.methods.is_empty()),
            "Matched prompt rule; session user will be prompted.",
        ),
        EgressAction::InterceptAndInject { injections } => (
            if protocol == ServiceProtocol::GitSsh {
                EgressTrafficDecision::GitSshSigned
            } else {
                EgressTrafficDecision::Injected
            },
            injections
                .iter()
                .map(|s| s.credential_slot.clone())
                .collect(),
            is_tls_proto,
            "Matched credential injection rule.",
        ),
        EgressAction::Deny => unreachable!(),
    };
    EgressSimulateResult {
        decision,
        matched_rule_id: Some(rule.id.clone()),
        matched_rule_label: (!rule.label.is_empty()).then(|| rule.label.clone()),
        canonical_path,
        injected_slots,
        requires_tls_interception: needs_tls
            || (is_tls_proto && policy.tls == TlsInspection::Intercept),
        reason: reason.to_owned(),
        near_misses: Vec::new(),
    }
}

/// Resolves effective placement description shown in the simulator and inspector.
pub const fn effective_placement_label(placement: EgressPlacement) -> &'static str {
    match placement {
        EgressPlacement::Auto => "Auto (Gatehouse on JIT workers, Orchestrator on host)",
        EgressPlacement::Orchestrator => "Orchestrator (Tier 1)",
        EgressPlacement::Gatehouse => "Gatehouse (Tier 2 zero-secret worker)",
    }
}
