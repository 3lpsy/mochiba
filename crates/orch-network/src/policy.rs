use crate::NetworkError;
use crate::policy_match::{
    canonical, is_canonical_hostname, is_host_match, is_host_pattern_match, is_ip_match,
    is_ip_pattern_match, is_public,
};
use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressRule, EnsureValid, NetworkPolicy, NetworkPolicyMode,
    NetworkRule, ServiceProtocol,
};
use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    Deny,
    Prompt,
}

pub struct PolicyEvaluator {
    policy: NetworkPolicy,
}
impl PolicyEvaluator {
    pub fn new(policy: NetworkPolicy) -> Result<Self, NetworkError> {
        policy
            .ensure_valid()
            .map_err(|error| NetworkError::Invalid(error.to_string()))?;
        Ok(Self { policy })
    }
    pub fn policy(&self) -> &NetworkPolicy {
        &self.policy
    }

    /// Static destination evaluation; DNS answers still require `evaluate` before dialing.
    pub fn evaluate_destination(
        &self,
        host: &str,
        port: u16,
        protocol: ServiceProtocol,
    ) -> PolicyDecision {
        if port == 0 {
            return PolicyDecision::Deny;
        }
        if let Ok(address) = host.parse::<IpAddr>() {
            return self.evaluate(host, &[address], port, protocol);
        }
        if !is_canonical_hostname(host) {
            return PolicyDecision::Deny;
        }
        if self.is_host_denied(host, port, protocol) {
            return PolicyDecision::Deny;
        }
        if self.is_host_allowed(host, port, protocol) {
            return PolicyDecision::Allow;
        }
        unmatched_decision(self.policy.mode)
    }

    /// Static destination validation; DNS answers still require `ensure_allowed` before dialing.
    pub fn ensure_destination_allowed(
        &self,
        host: &str,
        port: u16,
        protocol: ServiceProtocol,
    ) -> Result<(), NetworkError> {
        if let Ok(address) = host.parse::<IpAddr>() {
            return self.ensure_allowed(host, &[address], port, protocol);
        }
        NetworkRule {
            destination: DestinationPattern::Host { name: host.into() },
            protocol,
            ports: vec![port],
        }
        .ensure_valid()
        .map_err(|error| NetworkError::Invalid(error.to_string()))?;
        if self.evaluate_destination(host, port, protocol) == PolicyDecision::Allow {
            Ok(())
        } else {
            Err(NetworkError::Denied)
        }
    }

    /// Evaluates host and every resolved IP across all three policy modes.
    pub fn evaluate(
        &self,
        host: &str,
        addresses: &[IpAddr],
        port: u16,
        protocol: ServiceProtocol,
    ) -> PolicyDecision {
        if addresses.is_empty() || addresses.len() > 64 || port == 0 {
            return PolicyDecision::Deny;
        }
        if let Ok(literal) = host.parse::<IpAddr>() {
            let expected = canonical(literal);
            if addresses
                .iter()
                .any(|address| canonical(*address) != expected)
            {
                return PolicyDecision::Deny;
            }
        } else if !is_canonical_hostname(host) {
            return PolicyDecision::Deny;
        }
        if self.is_host_denied(host, port, protocol) {
            return PolicyDecision::Deny;
        }
        let domain_allowed = self.is_host_allowed(host, port, protocol);
        let mut all_explicitly_allowed = true;
        for original in addresses {
            let address = canonical(*original);
            if self.is_ip_denied(address, *original, port, protocol) {
                return PolicyDecision::Deny;
            }
            let ip_allowed = self.is_ip_allowed(address, port, protocol);
            if !is_public(address) && !ip_allowed {
                return PolicyDecision::Deny;
            }
            if !(ip_allowed || (domain_allowed && is_public(address))) {
                all_explicitly_allowed = false;
            }
        }
        if all_explicitly_allowed {
            PolicyDecision::Allow
        } else {
            unmatched_decision(self.policy.mode)
        }
    }

    /// Every DNS answer must pass. Callers connect directly to these checked addresses.
    pub fn ensure_allowed(
        &self,
        host: &str,
        addresses: &[IpAddr],
        port: u16,
        protocol: ServiceProtocol,
    ) -> Result<(), NetworkError> {
        if self.evaluate(host, addresses, port, protocol) == PolicyDecision::Allow {
            Ok(())
        } else {
            Err(NetworkError::Denied)
        }
    }

    fn is_host_denied(&self, host: &str, port: u16, protocol: ServiceProtocol) -> bool {
        self.policy
            .deny
            .iter()
            .any(|rule| is_host_match(rule, host, port, protocol))
            || self.policy.rules.iter().any(|rule| {
                is_unconstrained_rule(rule, true)
                    && is_host_pattern_match(
                        &rule.matcher.destination,
                        rule.matcher.protocol,
                        &rule.matcher.ports,
                        host,
                        port,
                        protocol,
                    )
            })
    }

    fn is_host_allowed(&self, host: &str, port: u16, protocol: ServiceProtocol) -> bool {
        self.policy
            .allow
            .iter()
            .any(|rule| is_host_match(rule, host, port, protocol))
            || self.policy.rules.iter().any(|rule| {
                is_unconstrained_rule(rule, false)
                    && is_host_pattern_match(
                        &rule.matcher.destination,
                        rule.matcher.protocol,
                        &rule.matcher.ports,
                        host,
                        port,
                        protocol,
                    )
            })
    }

    fn is_ip_denied(
        &self,
        address: IpAddr,
        original: IpAddr,
        port: u16,
        protocol: ServiceProtocol,
    ) -> bool {
        self.policy.deny.iter().any(|rule| {
            is_ip_match(rule, address, port, protocol)
                || is_ip_match(rule, original, port, protocol)
        }) || self.policy.rules.iter().any(|rule| {
            is_unconstrained_rule(rule, true)
                && (is_ip_pattern_match(
                    &rule.matcher.destination,
                    rule.matcher.protocol,
                    &rule.matcher.ports,
                    address,
                    port,
                    protocol,
                ) || is_ip_pattern_match(
                    &rule.matcher.destination,
                    rule.matcher.protocol,
                    &rule.matcher.ports,
                    original,
                    port,
                    protocol,
                ))
        })
    }

    fn is_ip_allowed(&self, address: IpAddr, port: u16, protocol: ServiceProtocol) -> bool {
        self.policy
            .allow
            .iter()
            .any(|rule| is_ip_match(rule, address, port, protocol))
            || self.policy.rules.iter().any(|rule| {
                is_unconstrained_rule(rule, false)
                    && is_ip_pattern_match(
                        &rule.matcher.destination,
                        rule.matcher.protocol,
                        &rule.matcher.ports,
                        address,
                        port,
                        protocol,
                    )
            })
    }
}

fn is_unconstrained_rule(rule: &EgressRule, is_deny: bool) -> bool {
    let action_matches = if is_deny {
        matches!(rule.action, EgressAction::Deny)
    } else {
        matches!(rule.action, EgressAction::Allow)
    };
    rule.enabled
        && action_matches
        && rule.matcher.methods.is_empty()
        && rule.matcher.paths.is_empty()
}

fn unmatched_decision(mode: NetworkPolicyMode) -> PolicyDecision {
    match mode {
        NetworkPolicyMode::DefaultDeny => PolicyDecision::Deny,
        NetworkPolicyMode::DefaultAllow => PolicyDecision::Allow,
        NetworkPolicyMode::Prompt => PolicyDecision::Prompt,
    }
}
