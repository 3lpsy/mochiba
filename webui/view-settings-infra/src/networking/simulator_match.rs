//! Rule, destination, CIDR, IP guard, and path matching helpers for the client-side simulator.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressRule, EgressSimulateRequest, NetworkPolicyDefinition,
    NetworkRule, PathPattern, ServiceProtocol,
};

use super::probe::percent_decode_ascii;

/// Returns true when `ip` is globally routable (not loopback, private, link-local, or special).
pub(super) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (64..=127).contains(&o[1]);
    let is_bench = o[0] == 198 && matches!(o[1], 18 | 19);
    let is_reserved = o[0] >= 240;
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_cgnat
        || is_bench
        || is_reserved)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let s = ip.segments();
    let is_ula = (s[0] & 0xfe00) == 0xfc00;
    let is_link_local = (s[0] & 0xffc0) == 0xfe80;
    let is_doc = s[0] == 0x2001 && s[1] == 0x0db8;
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_ula
        || is_link_local
        || is_doc)
}

/// Returns true when every candidate IP is public or covered by an unconstrained IP/CIDR allow.
pub(super) fn is_default_ip_set_permitted(
    policy: &NetworkPolicyDefinition,
    host: &str,
    resolved_ips: &[IpAddr],
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    let literal = host.trim().parse::<IpAddr>().ok();
    literal
        .into_iter()
        .chain(resolved_ips.iter().copied())
        .all(|ip| is_public_ip(ip) || is_unconstrained_ip_allow(policy, ip, port, protocol))
}

fn is_unconstrained_ip_allow(
    policy: &NetworkPolicyDefinition,
    ip: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    policy.allow.iter().any(|r| {
        r.protocol == protocol && r.ports.contains(&port) && is_dest_ip_match(&r.destination, ip)
    }) || policy.rules.iter().any(|r| {
        r.enabled
            && matches!(r.action, EgressAction::Allow)
            && r.matcher.paths.is_empty()
            && r.matcher.methods.is_empty()
            && r.matcher.protocol == protocol
            && r.matcher.ports.contains(&port)
            && is_dest_ip_match(&r.matcher.destination, ip)
    })
}

fn is_dest_ip_match(pattern: &DestinationPattern, ip: IpAddr) -> bool {
    match pattern {
        DestinationPattern::Ip { address } => *address == ip,
        DestinationPattern::Cidr { address, prefix } => is_ip_in_cidr(ip, *address, *prefix),
        _ => false,
    }
}

/// Returns true when `earlier` strictly shadows `target`.
pub(super) fn is_rule_shadowed_by(target: &EgressRule, earlier: &EgressRule) -> bool {
    let earlier_is_deny = matches!(earlier.action, EgressAction::Deny);
    let target_is_deny = matches!(target.action, EgressAction::Deny);
    if earlier_is_deny != target_is_deny && !earlier_is_deny {
        return false;
    }
    if earlier.matcher.protocol != target.matcher.protocol
        || !target
            .matcher
            .ports
            .iter()
            .all(|p| earlier.matcher.ports.contains(p))
        || !is_destination_covered(&earlier.matcher.destination, &target.matcher.destination)
    {
        return false;
    }
    let methods_covered = earlier.matcher.methods.is_empty()
        || (!target.matcher.methods.is_empty()
            && target
                .matcher
                .methods
                .iter()
                .all(|m| earlier.matcher.methods.contains(m)));
    let paths_covered = earlier.matcher.paths.is_empty()
        || (!target.matcher.paths.is_empty()
            && target.matcher.paths.iter().all(|p| {
                earlier
                    .matcher
                    .paths
                    .iter()
                    .any(|ep| is_path_covered(ep, p))
            }));
    let git_ssh_covered = match (&earlier.matcher.git_ssh, &target.matcher.git_ssh) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(eg), Some(tg)) => {
            eg.key_purpose == tg.key_purpose
                && (eg.allowed_users.is_empty()
                    || (!tg.allowed_users.is_empty()
                        && tg
                            .allowed_users
                            .iter()
                            .all(|u| eg.allowed_users.contains(u))))
        }
    };
    methods_covered && paths_covered && git_ssh_covered
}

fn is_destination_covered(broader: &DestinationPattern, narrower: &DestinationPattern) -> bool {
    match (broader, narrower) {
        (a, b) if a == b => true,
        (DestinationPattern::Subdomains { suffix }, DestinationPattern::Host { name }) => {
            name.ends_with(&format!(".{suffix}"))
        }
        (
            DestinationPattern::Subdomains { suffix },
            DestinationPattern::Subdomains { suffix: sub },
        ) => sub == suffix || sub.ends_with(&format!(".{suffix}")),
        _ => false,
    }
}

fn is_path_covered(broader: &PathPattern, narrower: &PathPattern) -> bool {
    match (broader, narrower) {
        (a, b) if a == b => true,
        (
            PathPattern::Prefix { value: pref },
            PathPattern::Prefix { value }
            | PathPattern::Exact { value }
            | PathPattern::Glob { value },
        ) => value.starts_with(pref),
        _ => false,
    }
}

/// Returns true when a legacy L4 `NetworkRule` matches the simulated destination.
pub(super) fn is_legacy_rule_match(
    rule: &NetworkRule,
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
    ips: &[IpAddr],
) -> bool {
    rule.protocol == protocol
        && rule.ports.contains(&port)
        && is_destination_match(&rule.destination, host, ips)
}

/// Returns true when an ordered `EgressRule` matches the simulated request.
pub(super) fn is_egress_rule_match(
    rule: &EgressRule,
    req: &EgressSimulateRequest,
    canonical_path: Option<&str>,
    is_deny: bool,
) -> bool {
    let m = &rule.matcher;
    if m.protocol != req.protocol
        || !m.ports.contains(&req.port)
        || !is_destination_match(&m.destination, &req.host, &req.resolved_ips)
    {
        return false;
    }
    if !m.methods.is_empty() && req.method.is_none_or(|method| !m.methods.contains(&method)) {
        return false;
    }
    if !m.paths.is_empty() {
        let Some(path) = canonical_path else {
            return false;
        };
        let decoded = percent_decode_ascii(path);
        let matched = m.paths.iter().any(|pattern| {
            is_path_match(pattern, path, is_deny)
                || (is_deny && is_path_match(pattern, &decoded, true))
        });
        if !matched {
            return false;
        }
    }
    if let Some(git) = &m.git_ssh {
        if !git.allowed_users.is_empty()
            && req
                .ssh_user
                .as_deref()
                .is_none_or(|u| !git.allowed_users.iter().any(|allowed| allowed == u))
        {
            return false;
        }
        if let Some(purpose) = req.ssh_key_purpose
            && purpose != git.key_purpose
        {
            return false;
        }
    }
    true
}

pub(super) fn is_destination_match(
    pattern: &DestinationPattern,
    host: &str,
    ips: &[IpAddr],
) -> bool {
    let host_lower = host.to_ascii_lowercase();
    match pattern {
        DestinationPattern::Host { name } => host_lower == name.to_ascii_lowercase(),
        DestinationPattern::Subdomains { suffix } => {
            let s = suffix.to_ascii_lowercase();
            // Match strict subdomains only (not bare apex), matching egress-engine compile.rs.
            host_lower
                .strip_suffix(&s)
                .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
        }
        DestinationPattern::Ip { address } => {
            host_lower.parse::<IpAddr>().ok() == Some(*address) || ips.contains(address)
        }
        DestinationPattern::Cidr { address, prefix } => host_lower
            .parse::<IpAddr>()
            .ok()
            .into_iter()
            .chain(ips.iter().copied())
            .any(|ip| is_ip_in_cidr(ip, *address, *prefix)),
    }
}

fn is_ip_in_cidr(ip: IpAddr, net: IpAddr, prefix: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if prefix == 0 {
                0
            } else {
                !0_u32 << (32 - prefix.min(32))
            };
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if prefix == 0 {
                0
            } else {
                !0_u128 << (128 - prefix.min(128))
            };
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

pub(super) fn is_path_match(pattern: &PathPattern, path: &str, case_insensitive: bool) -> bool {
    let norm = |s: &str| {
        if case_insensitive {
            s.to_ascii_lowercase()
        } else {
            s.to_owned()
        }
    };
    let p = norm(path);
    match pattern {
        PathPattern::Exact { value } => p == norm(value),
        PathPattern::Prefix { value } => p.starts_with(&norm(value)),
        PathPattern::Glob { value } => is_glob_match(&norm(value), &p),
    }
}

fn is_glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti, mut star, mut back) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == t[ti] || p[pi] == b'?') {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            back = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            back += 1;
            ti = back;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}
