use std::net::IpAddr;

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressRule, EnsureValid, HttpMethod,
    NetworkPolicy, NetworkRule, ServiceProtocol,
};

use crate::EgressError;
use crate::ssh::KnownHosts;

const MAX_POLICY_RULES: usize = 1024;

/// Warning produced when an earlier rule shadows a narrower or credential-injecting rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowedRuleWarning {
    pub earlier_rule_id: String,
    pub shadowed_rule_id: String,
    pub reason: String,
}

/// Validated, compiled egress policy ready for runtime evaluation and dry-run simulation.
#[derive(Debug, Clone)]
pub struct CompiledEgressPolicy {
    policy: NetworkPolicy,
}

impl CompiledEgressPolicy {
    pub fn policy(&self) -> &NetworkPolicy {
        &self.policy
    }

    pub fn is_tls_interception_required(&self) -> bool {
        self.policy.is_tls_interception_required()
    }

    pub fn is_socks5_enabled(&self) -> bool {
        self.policy.socks5_enabled
            || self
                .policy
                .rules
                .iter()
                .any(|r| r.enabled && r.matcher.protocol == ServiceProtocol::Socks5)
    }

    pub fn is_git_ssh_enabled(&self) -> bool {
        self.policy
            .rules
            .iter()
            .any(|r| r.enabled && r.matcher.protocol == ServiceProtocol::GitSsh)
    }

    /// Returns enabled `GitSsh` rules that permit or inject SSH access.
    pub fn git_ssh_rules(&self) -> Vec<&EgressRule> {
        self.policy
            .rules
            .iter()
            .filter(|r| {
                r.enabled
                    && r.matcher.protocol == ServiceProtocol::GitSsh
                    && !matches!(r.action, EgressAction::Deny)
            })
            .collect()
    }

    /// Adds or updates a session rule while enforcing the 1024-rule cap and preserving Deny rules.
    pub fn add_session_rule(&mut self, rule: EgressRule) -> Result<(), EgressError> {
        rule.ensure_valid()
            .map_err(|err| EgressError::InvalidPolicy(err.to_string()))?;
        validate_rule_known_hosts(&rule)?;
        if let Some(pos) = self.policy.rules.iter().position(|r| r.id == rule.id) {
            if matches!(self.policy.rules[pos].action, EgressAction::Deny) {
                return Err(EgressError::InvalidPolicy(
                    "cannot replace an existing deny rule".into(),
                ));
            }
            self.policy.rules[pos] = rule;
        } else {
            let total = self.policy.allow.len() + self.policy.deny.len() + self.policy.rules.len();
            if total >= MAX_POLICY_RULES {
                return Err(EgressError::InvalidPolicy(
                    "policy rule limit (1024) exceeded".into(),
                ));
            }
            self.policy.rules.push(rule);
        }
        Ok(())
    }

    /// Detects earlier allow/prompt rules that shadow later narrower or credential-injecting rules.
    pub fn detect_shadowed_rules(&self) -> Vec<ShadowedRuleWarning> {
        let mut warnings = Vec::new();
        let active: Vec<&EgressRule> = self
            .policy
            .rules
            .iter()
            .filter(|r| r.enabled && !matches!(r.action, EgressAction::Deny))
            .collect();
        for (idx, later) in active.iter().enumerate() {
            for earlier in &active[..idx] {
                if is_rule_broader(&earlier.matcher, &later.matcher) {
                    warnings.push(ShadowedRuleWarning {
                        earlier_rule_id: earlier.id.clone(),
                        shadowed_rule_id: later.id.clone(),
                        reason: format!(
                            "rule '{}' matches a superset of traffic for '{}'",
                            earlier.id, later.id
                        ),
                    });
                    break;
                }
            }
        }
        warnings
    }
}

/// Validates and compiles a wire `NetworkPolicy` into an executable `CompiledEgressPolicy`.
pub fn compile_policy(policy: NetworkPolicy) -> Result<CompiledEgressPolicy, EgressError> {
    policy
        .ensure_valid()
        .map_err(|err| EgressError::InvalidPolicy(err.to_string()))?;
    for rule in &policy.rules {
        validate_rule_known_hosts(rule)?;
    }
    Ok(CompiledEgressPolicy { policy })
}

fn validate_rule_known_hosts(rule: &EgressRule) -> Result<(), EgressError> {
    if let Some(gs) = &rule.matcher.git_ssh
        && !gs.known_hosts.is_empty()
    {
        KnownHosts::parse(&gs.known_hosts)?;
    }
    Ok(())
}

pub(crate) fn is_canonical_hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

pub(crate) fn canonical_ip(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 @ IpAddr::V4(_) => v4,
    }
}

pub(crate) fn is_public_ip(address: IpAddr) -> bool {
    match canonical_ip(address) {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_documentation()
                && a != 0
                && a < 240
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && b == 0)
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            (seg[0] & 0xe000) == 0x2000
                && !(seg[0] == 0x2001 && (seg[1] < 0x200 || seg[1] == 0xdb8))
                && seg[0] != 0x2002
                && v6.to_ipv4_mapped().is_none()
        }
    }
}

pub(crate) fn is_dest_host_match(pattern: &DestinationPattern, host: &str) -> bool {
    match pattern {
        DestinationPattern::Host { name } => host.eq_ignore_ascii_case(name),
        DestinationPattern::Subdomains { suffix } => host
            .to_ascii_lowercase()
            .strip_suffix(&suffix.to_ascii_lowercase())
            .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.')),
        _ => false,
    }
}

pub(crate) fn is_dest_ip_match(pattern: &DestinationPattern, address: IpAddr) -> bool {
    let addr = canonical_ip(address);
    match *pattern {
        DestinationPattern::Ip { address: allowed } => addr == canonical_ip(allowed),
        DestinationPattern::Cidr {
            address: network,
            prefix,
        } => match (addr, canonical_ip(network)) {
            (IpAddr::V4(a), IpAddr::V4(n)) => {
                // Adjust prefix if an IPv4-mapped IPv6 CIDR (>= 96) was canonicalized to V4.
                let v4_prefix = if network.is_ipv6() && prefix >= 96 {
                    prefix - 96
                } else {
                    prefix
                };
                is_in_network(
                    u128::from(u32::from(a)),
                    u128::from(u32::from(n)),
                    v4_prefix,
                    32,
                )
            }
            (IpAddr::V6(a), IpAddr::V6(n)) => {
                is_in_network(u128::from(a), u128::from(n), prefix, 128)
            }
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn is_legacy_host_match(
    rule: &NetworkRule,
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    rule.protocol == protocol
        && rule.ports.contains(&port)
        && is_dest_host_match(&rule.destination, host)
}

pub(crate) fn is_legacy_ip_match(
    rule: &NetworkRule,
    address: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    rule.protocol == protocol
        && rule.ports.contains(&port)
        && is_dest_ip_match(&rule.destination, address)
}

pub(crate) fn is_method_match(methods: &[HttpMethod], method: Option<HttpMethod>) -> bool {
    methods.is_empty() || method.is_some_and(|m| methods.contains(&m))
}

fn is_in_network(address: u128, network: u128, prefix: u8, width: u8) -> bool {
    prefix == 0 || (prefix <= width && address >> (width - prefix) == network >> (width - prefix))
}

fn is_rule_broader(earlier: &EgressMatch, later: &EgressMatch) -> bool {
    if earlier.protocol != later.protocol || !later.ports.iter().all(|p| earlier.ports.contains(p))
    {
        return false;
    }
    let dest_covers = match (&earlier.destination, &later.destination) {
        (a, b) if a == b => true,
        (DestinationPattern::Subdomains { suffix }, DestinationPattern::Host { name }) => {
            is_dest_host_match(
                &DestinationPattern::Subdomains {
                    suffix: suffix.clone(),
                },
                name,
            )
        }
        (DestinationPattern::Cidr { .. }, DestinationPattern::Ip { address }) => {
            is_dest_ip_match(&earlier.destination, *address)
        }
        _ => false,
    };
    let methods_cover = earlier.methods.is_empty()
        || (!later.methods.is_empty() && later.methods.iter().all(|m| earlier.methods.contains(m)));
    dest_covers && methods_cover && earlier.paths.is_empty()
}
