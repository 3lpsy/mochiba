use std::net::IpAddr;

use gatehouse_wire::EgressRule;

use super::compile::{
    canonical_ip, is_canonical_hostname, is_dest_host_match, is_dest_ip_match, is_method_match,
};
use super::matcher::{EgressEvalInput, EvalMethod};
use super::path::is_path_match;

pub(super) fn validate_input(input: &EgressEvalInput<'_>) -> Result<String, &'static str> {
    if input.port == 0 {
        return Err("port must be nonzero");
    }
    let host_lower = input.host.to_ascii_lowercase();
    let host_ip = host_lower.parse::<IpAddr>().ok();
    if host_ip.is_none() && !is_canonical_hostname(&host_lower) {
        return Err("invalid destination hostname");
    }
    if let Some(literal) = host_ip
        && !input.resolved_ips.is_empty()
        && input
            .resolved_ips
            .iter()
            .any(|ip| canonical_ip(*ip) != canonical_ip(literal))
    {
        return Err("resolved IP does not match IP literal");
    }
    if input.resolved_ips.len() > 64 {
        return Err("too many resolved IP addresses");
    }
    Ok(host_lower)
}

pub(super) fn is_egress_rule_match(
    rule: &EgressRule,
    host_lower: &str,
    input: &EgressEvalInput<'_>,
    canon_path: Option<&str>,
    decoded_path: Option<&str>,
    is_deny: bool,
) -> bool {
    let m = &rule.matcher;
    if m.protocol != input.protocol || !m.ports.contains(&input.port) {
        return false;
    }
    let dest_matches = is_dest_host_match(&m.destination, host_lower)
        || host_lower
            .parse::<IpAddr>()
            .is_ok_and(|ip| is_dest_ip_match(&m.destination, ip))
        || input
            .resolved_ips
            .iter()
            .any(|ip| is_dest_ip_match(&m.destination, *ip));
    if !dest_matches {
        return false;
    }
    match input.method {
        EvalMethod::Known(method) if !is_method_match(&m.methods, Some(method)) => return false,
        EvalMethod::Unknown if !m.methods.is_empty() => return false,
        EvalMethod::NotApplicable if is_deny && !m.methods.is_empty() => return false,
        _ => {}
    }
    if !m.paths.is_empty() {
        let Some(cp) = canon_path else {
            return !is_deny;
        };
        let path_matched = if is_deny {
            let dp = decoded_path.unwrap_or(cp);
            m.paths
                .iter()
                .any(|p| is_path_match(p, cp, true) || is_path_match(p, dp, true))
        } else {
            m.paths.iter().any(|p| is_path_match(p, cp, false))
        };
        if !path_matched {
            return false;
        }
    }
    if let Some(git_ssh) = &m.git_ssh {
        if let Some(user) = input.ssh_user
            && !git_ssh.allowed_users.is_empty()
            && !git_ssh.allowed_users.iter().any(|u| u == user)
        {
            return false;
        }
        if let Some(purpose) = input.ssh_key_purpose
            && git_ssh.key_purpose != purpose
        {
            return false;
        }
    }
    true
}
