use std::net::IpAddr;

use gatehouse_wire::{EgressAction, EgressRule, NetworkPolicy, ServiceProtocol};

use super::compile::{CompiledEgressPolicy, is_dest_ip_match, is_legacy_ip_match, is_public_ip};

/// Returns true if an unconstrained Allow (or legacy allow) IP/CIDR rule covers `(ip, port, proto)`.
pub(crate) fn is_unconstrained_ip_allow(
    policy: &NetworkPolicy,
    ip: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    policy
        .allow
        .iter()
        .any(|r| is_legacy_ip_match(r, ip, port, protocol))
        || policy.rules.iter().any(|r| {
            r.enabled
                && matches!(r.action, EgressAction::Allow)
                && r.matcher.paths.is_empty()
                && r.matcher.methods.is_empty()
                && r.matcher.protocol == protocol
                && r.matcher.ports.contains(&port)
                && is_dest_ip_match(&r.matcher.destination, ip)
        })
}

/// Returns true if an explicit IP/CIDR rule (Allow, Prompt, or Inject) matches `(ip, port, proto)`.
pub(crate) fn is_explicit_ip_literal_rule(
    policy: &NetworkPolicy,
    ip: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    is_unconstrained_ip_allow(policy, ip, port, protocol)
        || policy.rules.iter().any(|r| {
            r.enabled
                && !matches!(r.action, EgressAction::Deny)
                && r.matcher.protocol == protocol
                && r.matcher.ports.contains(&port)
                && is_dest_ip_match(&r.matcher.destination, ip)
        })
}

impl CompiledEgressPolicy {
    /// Returns true if every resolved IP is public or covered by an unconstrained IP/CIDR allow.
    pub fn is_ip_set_permitted(
        &self,
        resolved_ips: &[IpAddr],
        port: u16,
        protocol: ServiceProtocol,
    ) -> bool {
        resolved_ips.iter().all(|ip| {
            is_public_ip(*ip) || is_unconstrained_ip_allow(self.policy(), *ip, port, protocol)
        })
    }

    pub(super) fn is_resolved_ips_permitted(
        &self,
        resolved_ips: &[IpAddr],
        winning_rule: Option<&EgressRule>,
        port: u16,
        protocol: ServiceProtocol,
    ) -> bool {
        if resolved_ips.is_empty() {
            return true;
        }
        resolved_ips.iter().all(|ip| {
            if is_public_ip(*ip) {
                return true;
            }
            if let Some(rule) = winning_rule {
                // Credential injection onto a non-public IP requires that rule itself to name it.
                if matches!(rule.action, EgressAction::InterceptAndInject { .. }) {
                    return is_dest_ip_match(&rule.matcher.destination, *ip);
                }
                if is_dest_ip_match(&rule.matcher.destination, *ip) {
                    return true;
                }
            }
            is_unconstrained_ip_allow(self.policy(), *ip, port, protocol)
        })
    }
}
