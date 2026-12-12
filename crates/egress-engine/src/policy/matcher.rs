use std::net::IpAddr;

use gatehouse_wire::{
    EgressAction, HttpMethod, InjectionSpec, NetworkPolicyMode, ServiceProtocol, SshKeyPurpose,
    UpstreamProxyConfig,
};

use super::compile::{
    CompiledEgressPolicy, is_legacy_host_match, is_legacy_ip_match, is_public_ip,
};
use super::path::{canonical_path, fully_percent_decoded};
use super::rule_match::{is_egress_rule_match, validate_input};

/// Distinguishes L4 checks without an HTTP method from known and unrecognized L7 HTTP verbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalMethod {
    NotApplicable,
    Known(HttpMethod),
    Unknown,
}

impl From<Option<HttpMethod>> for EvalMethod {
    fn from(value: Option<HttpMethod>) -> Self {
        match value {
            Some(method) => Self::Known(method),
            None => Self::NotApplicable,
        }
    }
}

/// Structured input for L4/L7/Git-SSH egress evaluation.
#[derive(Debug, Clone)]
pub struct EgressEvalInput<'a> {
    pub host: &'a str,
    pub port: u16,
    pub protocol: ServiceProtocol,
    pub method: EvalMethod,
    pub raw_path: Option<&'a str>,
    pub resolved_ips: &'a [IpAddr],
    pub ssh_user: Option<&'a str>,
    pub ssh_key_purpose: Option<SshKeyPurpose>,
}

/// Evaluation verdict emitted by `CompiledEgressPolicy::evaluate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EgressEvalOutcome {
    Allow {
        rule_id: Option<String>,
        rule_label: Option<String>,
        rule_protocol: Option<ServiceProtocol>,
        upstream_ca_pem: Option<String>,
        upstream_proxy: Option<UpstreamProxyConfig>,
        canonical_path: Option<String>,
        reason: String,
    },
    InterceptAndInject {
        rule_id: String,
        rule_label: String,
        rule_protocol: ServiceProtocol,
        injections: Vec<InjectionSpec>,
        upstream_ca_pem: Option<String>,
        upstream_proxy: Option<UpstreamProxyConfig>,
        canonical_path: Option<String>,
        reason: String,
    },
    Prompt {
        rule_id: Option<String>,
        rule_label: Option<String>,
        canonical_path: Option<String>,
        reason: String,
    },
    Deny {
        rule_id: Option<String>,
        rule_label: Option<String>,
        canonical_path: Option<String>,
        reason: String,
    },
}

impl CompiledEgressPolicy {
    /// Evaluates L4/L7/Git-SSH policy with global Deny-before-Allow and canonical path checks.
    pub fn evaluate(&self, input: &EgressEvalInput<'_>) -> EgressEvalOutcome {
        let host_lower = match validate_input(input) {
            Ok(host) => host,
            Err(reason) => return deny(None, None, None, reason),
        };
        let canon_path = match input.raw_path {
            Some(raw) => match canonical_path(raw) {
                Ok(p) => Some(p),
                Err(err) => return deny(None, None, None, &err.to_string()),
            },
            None => None,
        };
        let decoded_path = canon_path.as_deref().map(fully_percent_decoded);

        // Pass 1: Global Deny-before-Allow across legacy `deny` and ordered `rules`.
        if let Some(outcome) = self.eval_deny_pass(
            &host_lower,
            input,
            canon_path.as_deref(),
            decoded_path.as_deref(),
        ) {
            return outcome;
        }
        // Unrecognized L7 HTTP methods fail closed after checking unconditional Deny rules.
        if input.method == EvalMethod::Unknown {
            return deny(None, None, canon_path, "unsupported HTTP method");
        }

        // Pass 2: First matching Allow / Prompt / InterceptAndInject ordered rule.
        if let Some(outcome) = self.eval_ordered_pass(
            &host_lower,
            input,
            canon_path.as_deref(),
            decoded_path.as_deref(),
        ) {
            return outcome;
        }

        // Pass 3: Legacy `allow` rules and Pass 4: Non-public IP guard + policy mode fallback.
        self.eval_legacy_and_default(&host_lower, input, canon_path)
    }

    /// Checks whether a TLS CONNECT tunnel to `(host, port)` can proceed (at L4) before L7 MITM.
    pub fn is_connect_permitted(
        &self,
        host: &str,
        port: u16,
        resolved_ips: &[IpAddr],
    ) -> EgressEvalOutcome {
        let https_eval = self.evaluate(&EgressEvalInput {
            host,
            port,
            protocol: ServiceProtocol::Https,
            method: EvalMethod::NotApplicable,
            raw_path: None,
            resolved_ips,
            ssh_user: None,
            ssh_key_purpose: None,
        });
        if !matches!(https_eval, EgressEvalOutcome::Deny { .. }) {
            return https_eval;
        }
        let wss_eval = self.evaluate(&EgressEvalInput {
            host,
            port,
            protocol: ServiceProtocol::Wss,
            method: EvalMethod::NotApplicable,
            raw_path: None,
            resolved_ips,
            ssh_user: None,
            ssh_key_purpose: None,
        });
        if !matches!(wss_eval, EgressEvalOutcome::Deny { .. }) {
            return wss_eval;
        }
        https_eval
    }

    fn eval_deny_pass(
        &self,
        host_lower: &str,
        input: &EgressEvalInput<'_>,
        canon_path: Option<&str>,
        decoded_path: Option<&str>,
    ) -> Option<EgressEvalOutcome> {
        for rule in &self.policy().deny {
            if is_legacy_host_match(rule, host_lower, input.port, input.protocol) {
                return Some(deny(
                    None,
                    None,
                    canon_path.map(str::to_owned),
                    "matched legacy deny rule",
                ));
            }
            for ip in input.resolved_ips {
                if is_legacy_ip_match(rule, *ip, input.port, input.protocol) {
                    return Some(deny(
                        None,
                        None,
                        canon_path.map(str::to_owned),
                        "matched legacy IP deny rule",
                    ));
                }
            }
        }
        for rule in self
            .policy()
            .rules
            .iter()
            .filter(|r| r.enabled && matches!(r.action, EgressAction::Deny))
        {
            if is_egress_rule_match(rule, host_lower, input, canon_path, decoded_path, true) {
                return Some(deny(
                    Some(rule.id.clone()),
                    non_empty(&rule.label),
                    canon_path.map(str::to_owned),
                    "matched explicit deny rule",
                ));
            }
        }
        None
    }

    fn eval_ordered_pass(
        &self,
        host_lower: &str,
        input: &EgressEvalInput<'_>,
        canon_path: Option<&str>,
        decoded_path: Option<&str>,
    ) -> Option<EgressEvalOutcome> {
        for rule in self
            .policy()
            .rules
            .iter()
            .filter(|r| r.enabled && !matches!(r.action, EgressAction::Deny))
        {
            if !is_egress_rule_match(rule, host_lower, input, canon_path, decoded_path, false) {
                continue;
            }
            let cp = canon_path.map(str::to_owned);
            if !self.is_resolved_ips_permitted(
                input.resolved_ips,
                Some(rule),
                input.port,
                input.protocol,
            ) {
                return Some(deny(
                    Some(rule.id.clone()),
                    non_empty(&rule.label),
                    cp,
                    "destination resolved to a non-public IP without an explicit IP/CIDR rule",
                ));
            }
            let proxy = rule
                .upstream_proxy
                .clone()
                .or_else(|| self.policy().upstream_proxy.clone());
            return Some(match &rule.action {
                EgressAction::Allow => EgressEvalOutcome::Allow {
                    rule_id: Some(rule.id.clone()),
                    rule_label: non_empty(&rule.label),
                    rule_protocol: Some(rule.matcher.protocol),
                    upstream_ca_pem: rule.upstream_ca_pem.clone(),
                    upstream_proxy: proxy,
                    canonical_path: cp,
                    reason: "matched allow rule".into(),
                },
                EgressAction::InterceptAndInject { injections } => {
                    EgressEvalOutcome::InterceptAndInject {
                        rule_id: rule.id.clone(),
                        rule_label: rule.label.clone(),
                        rule_protocol: rule.matcher.protocol,
                        injections: injections.clone(),
                        upstream_ca_pem: rule.upstream_ca_pem.clone(),
                        upstream_proxy: proxy,
                        canonical_path: cp,
                        reason: "matched credential injection rule".into(),
                    }
                }
                EgressAction::Prompt => EgressEvalOutcome::Prompt {
                    rule_id: Some(rule.id.clone()),
                    rule_label: non_empty(&rule.label),
                    canonical_path: cp,
                    reason: "matched interactive prompt rule".into(),
                },
                EgressAction::Deny => unreachable!(),
            });
        }
        None
    }

    fn eval_legacy_and_default(
        &self,
        host_lower: &str,
        input: &EgressEvalInput<'_>,
        canon_path: Option<String>,
    ) -> EgressEvalOutcome {
        let legacy_host_allowed = self
            .policy()
            .allow
            .iter()
            .any(|rule| is_legacy_host_match(rule, host_lower, input.port, input.protocol));
        let all_ips_ok =
            self.is_resolved_ips_permitted(input.resolved_ips, None, input.port, input.protocol);
        let all_ips_legacy_allowed = !input.resolved_ips.is_empty()
            && input.resolved_ips.iter().all(|ip| {
                self.policy()
                    .allow
                    .iter()
                    .any(|rule| is_legacy_ip_match(rule, *ip, input.port, input.protocol))
                    || (legacy_host_allowed && is_public_ip(*ip))
            });
        if (input.resolved_ips.is_empty() && legacy_host_allowed) || all_ips_legacy_allowed {
            if !all_ips_ok {
                return deny(
                    None,
                    None,
                    canon_path,
                    "destination resolved to a non-public IP",
                );
            }
            return EgressEvalOutcome::Allow {
                rule_id: None,
                rule_label: None,
                rule_protocol: Some(input.protocol),
                upstream_ca_pem: None,
                upstream_proxy: self.policy().upstream_proxy.clone(),
                canonical_path: canon_path,
                reason: "matched legacy allow rule".into(),
            };
        }
        if !all_ips_ok {
            return deny(
                None,
                None,
                canon_path,
                "non-public IP blocked by default policy",
            );
        }
        match self.policy().mode {
            NetworkPolicyMode::DefaultDeny => deny(None, None, canon_path, "denied by default"),
            NetworkPolicyMode::DefaultAllow => EgressEvalOutcome::Allow {
                rule_id: None,
                rule_label: None,
                rule_protocol: None,
                upstream_ca_pem: None,
                upstream_proxy: self.policy().upstream_proxy.clone(),
                canonical_path: canon_path,
                reason: "allowed by default policy mode".into(),
            },
            NetworkPolicyMode::Prompt => EgressEvalOutcome::Prompt {
                rule_id: None,
                rule_label: None,
                canonical_path: canon_path,
                reason: "requires interactive operator approval".into(),
            },
        }
    }
}

fn deny(
    rule_id: Option<String>,
    rule_label: Option<String>,
    canonical_path: Option<String>,
    reason: &str,
) -> EgressEvalOutcome {
    EgressEvalOutcome::Deny {
        rule_id,
        rule_label,
        canonical_path,
        reason: reason.to_owned(),
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}
