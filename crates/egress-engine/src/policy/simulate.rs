use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressRule, EgressSimulateRequest, EgressSimulateResult,
    EgressTrafficDecision, ServiceProtocol,
};

use super::compile::CompiledEgressPolicy;
use super::matcher::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
use super::path::{canonical_path, is_path_match};

/// Dry-run evaluates a request against a compiled policy without opening network connections.
pub fn simulate_policy(
    compiled: &CompiledEgressPolicy,
    request: &EgressSimulateRequest,
) -> EgressSimulateResult {
    let outcome = compiled.evaluate(&EgressEvalInput {
        host: &request.host,
        port: request.port,
        protocol: request.protocol,
        method: EvalMethod::from(request.method),
        raw_path: request.path.as_deref(),
        resolved_ips: &request.resolved_ips,
        ssh_user: request.ssh_user.as_deref(),
        ssh_key_purpose: request.ssh_key_purpose,
    });
    let requires_tls = compiled.is_tls_interception_required()
        && matches!(
            request.protocol,
            ServiceProtocol::Https | ServiceProtocol::Wss
        );
    let near_misses = collect_near_misses(compiled.policy().rules.as_slice(), request);
    outcome_to_result(outcome, request.protocol, requires_tls, near_misses)
}

fn outcome_to_result(
    outcome: EgressEvalOutcome,
    protocol: ServiceProtocol,
    requires_tls: bool,
    near_misses: Vec<String>,
) -> EgressSimulateResult {
    let (decision, rule_id, rule_label, canonical_path, slots, tls, reason) = match outcome {
        EgressEvalOutcome::Allow {
            rule_id,
            rule_label,
            canonical_path,
            reason,
            ..
        } => (
            EgressTrafficDecision::Allowed,
            rule_id,
            rule_label,
            canonical_path,
            Vec::new(),
            requires_tls,
            reason,
        ),
        EgressEvalOutcome::InterceptAndInject {
            rule_id,
            rule_label,
            injections,
            canonical_path,
            reason,
            ..
        } => (
            if protocol == ServiceProtocol::GitSsh {
                EgressTrafficDecision::GitSshSigned
            } else {
                EgressTrafficDecision::Injected
            },
            Some(rule_id),
            (!rule_label.is_empty()).then_some(rule_label),
            canonical_path,
            injections.into_iter().map(|i| i.credential_slot).collect(),
            requires_tls || matches!(protocol, ServiceProtocol::Https | ServiceProtocol::Wss),
            reason,
        ),
        EgressEvalOutcome::Prompt {
            rule_id,
            rule_label,
            canonical_path,
            reason,
        } => (
            EgressTrafficDecision::Prompted,
            rule_id,
            rule_label,
            canonical_path,
            Vec::new(),
            requires_tls,
            reason,
        ),
        EgressEvalOutcome::Deny {
            rule_id,
            rule_label,
            canonical_path,
            reason,
        } => (
            if protocol == ServiceProtocol::GitSsh {
                EgressTrafficDecision::GitSshDenied
            } else {
                EgressTrafficDecision::Denied
            },
            rule_id,
            rule_label,
            canonical_path,
            Vec::new(),
            requires_tls,
            reason,
        ),
    };
    EgressSimulateResult {
        decision,
        near_misses: if rule_id.is_none() {
            near_misses
        } else {
            Vec::new()
        },
        matched_rule_id: rule_id,
        matched_rule_label: rule_label,
        canonical_path,
        injected_slots: slots,
        requires_tls_interception: tls,
        reason,
    }
}

fn collect_near_misses(rules: &[EgressRule], req: &EgressSimulateRequest) -> Vec<String> {
    let host_lower = req.host.trim().to_ascii_lowercase();
    let canon = req.path.as_deref().and_then(|p| canonical_path(p).ok());
    let mut out = Vec::new();
    for rule in rules {
        if !rule.enabled || matches!(rule.action, EgressAction::Deny) {
            continue;
        }
        if !is_host_destination_match(&rule.matcher.destination, &host_lower) {
            continue;
        }
        let name = if rule.label.is_empty() {
            rule.id.as_str()
        } else {
            rule.label.as_str()
        };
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
            let matched = canon.as_deref().is_some_and(|p| {
                rule.matcher
                    .paths
                    .iter()
                    .any(|pat| is_path_match(pat, p, false))
            });
            if !matched {
                let got = canon.as_deref().unwrap_or("(no path)");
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

fn is_host_destination_match(dest: &DestinationPattern, host_lower: &str) -> bool {
    match dest {
        DestinationPattern::Host { name } => host_lower == name.to_ascii_lowercase(),
        DestinationPattern::Subdomains { suffix } => {
            let s = suffix.to_ascii_lowercase();
            host_lower
                .strip_suffix(&s)
                .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
        }
        _ => false,
    }
}
