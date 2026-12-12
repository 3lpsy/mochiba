use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;

use gatehouse_wire::{
    CredentialLease, CredentialPurpose, DestinationPattern, EnsureValid,
    ExternalMcpLaunchDescriptor, MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE, NetworkPolicy,
    NetworkPolicyMode, NetworkRule, ServiceProtocol, StartSessionEnvelope, canonical_ip,
    mcp_header_env_name,
};
use orch_mcp::IpAllowCheck;
use url::{Host, Url};

use crate::CoreError;
use crate::manager::SessionExternalMcp;

/// Validates external MCP launch descriptors and lease scopes against the session assignment.
pub(crate) fn ensure_external_mcp_assignment(
    external: &SessionExternalMcp,
    envelope: &StartSessionEnvelope,
) -> Result<(), CoreError> {
    if external.scope.actor_id != envelope.actor_id
        || external.scope.session_id != envelope.request.session_id
        || external.scope.profile_id != envelope.request.profile_id
        || external.scope.harness != envelope.request.harness
    {
        return Err(CoreError::Unauthorized(
            "external MCP credential scope does not match the session",
        ));
    }
    if external.descriptors.len() > MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE {
        return Err(CoreError::Unauthorized(
            "external MCP server limit exceeded",
        ));
    }
    let mut seen = BTreeSet::new();
    for desc in &external.descriptors {
        desc.ensure_valid()?;
        if !seen.insert(desc.id.as_str()) {
            return Err(CoreError::Unauthorized("duplicate external MCP server ID"));
        }
        let expected_recipient = format!("mcp:{}", desc.id);
        for item in &desc.env_leases {
            ensure_lease_scope(
                &item.lease,
                envelope,
                &external.scope.orchestrator_id,
                &expected_recipient,
                &item.env_name,
            )?;
        }
        for item in &desc.header_leases {
            let expected_env = mcp_header_env_name(&item.header_name);
            ensure_lease_scope(
                &item.lease,
                envelope,
                &external.scope.orchestrator_id,
                &expected_recipient,
                &expected_env,
            )?;
        }
        if (!desc.env_leases.is_empty() || !desc.header_leases.is_empty())
            && external.broker.is_none()
        {
            return Err(CoreError::Unauthorized(
                "external MCP credentials require an authenticated credential broker",
            ));
        }
    }
    Ok(())
}

fn ensure_lease_scope(
    lease: &CredentialLease,
    envelope: &StartSessionEnvelope,
    orchestrator_id: &str,
    expected_recipient: &str,
    expected_env: &str,
) -> Result<(), CoreError> {
    lease.ensure_valid()?;
    if lease.actor_id != envelope.actor_id
        || lease.session_id != envelope.request.session_id
        || lease.orchestrator_id != orchestrator_id
        || lease.profile_id != envelope.request.profile_id
        || lease.harness != envelope.request.harness
        || lease.purpose != CredentialPurpose::McpServer
        || lease.recipient != expected_recipient
        || lease.environment_name != expected_env
    {
        return Err(CoreError::Unauthorized(
            "external MCP credential lease does not match session scope",
        ));
    }
    Ok(())
}

/// Checks whether a session's `NetworkPolicy` statically allows an external HTTPS MCP destination.
pub(crate) fn is_url_permitted_by_policy(url: &Url, policy: &NetworkPolicy) -> bool {
    let port = url.port_or_known_default().unwrap_or(443);
    let Some(host) = url.host() else {
        return false;
    };
    let matches_any = |rules: &[NetworkRule]| {
        rules
            .iter()
            .any(|rule| is_rule_matching_host(rule, &host, port, ServiceProtocol::Https))
    };
    if matches_any(&policy.deny) {
        return false;
    }
    match policy.mode {
        NetworkPolicyMode::DefaultDeny | NetworkPolicyMode::Prompt => matches_any(&policy.allow),
        NetworkPolicyMode::DefaultAllow => true,
    }
}

/// Builds a dial-time IP check that enforces `NetworkPolicy` `deny` `Ip`/`Cidr` rules on DNS answers.
pub(crate) fn ip_allow_check_for_policy(policy: &NetworkPolicy, port: u16) -> IpAllowCheck {
    let deny_destinations: Vec<DestinationPattern> = policy
        .deny
        .iter()
        .filter(|rule| rule.protocol == ServiceProtocol::Https && rule.ports.contains(&port))
        .filter(|rule| {
            matches!(
                rule.destination,
                DestinationPattern::Ip { .. } | DestinationPattern::Cidr { .. }
            )
        })
        .map(|rule| rule.destination.clone())
        .collect();
    Arc::new(move |ip: IpAddr| {
        !deny_destinations
            .iter()
            .any(|dest| is_ip_matching_dest(ip, dest))
    })
}

fn is_rule_matching_host(
    rule: &NetworkRule,
    host: &Host<&str>,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    if rule.protocol != protocol || !rule.ports.contains(&port) {
        return false;
    }
    match (host, &rule.destination) {
        (Host::Domain(domain), DestinationPattern::Host { name }) => {
            domain.trim_end_matches('.').eq_ignore_ascii_case(name)
        }
        (Host::Domain(domain), DestinationPattern::Subdomains { suffix }) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            lower
                .strip_suffix(&suffix.to_ascii_lowercase())
                .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
        }
        (Host::Ipv4(v4), dest) => is_ip_matching_dest(IpAddr::V4(*v4), dest),
        (Host::Ipv6(v6), dest) => is_ip_matching_dest(IpAddr::V6(*v6), dest),
        _ => false,
    }
}

fn is_ip_matching_dest(address: IpAddr, destination: &DestinationPattern) -> bool {
    let addr = canonical_ip(address);
    match destination {
        DestinationPattern::Ip { address: allowed } => addr == canonical_ip(*allowed),
        DestinationPattern::Cidr {
            address: network,
            prefix,
        } => match (addr, canonical_ip(*network)) {
            (IpAddr::V4(a), IpAddr::V4(n)) => {
                *prefix == 0
                    || (*prefix <= 32
                        && u128::from(u32::from(a)) >> (32 - *prefix)
                            == u128::from(u32::from(n)) >> (32 - *prefix))
            }
            (IpAddr::V6(a), IpAddr::V6(n)) => {
                *prefix == 0
                    || (*prefix <= 128
                        && u128::from(a) >> (128 - *prefix) == u128::from(n) >> (128 - *prefix))
            }
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn ensure_network_access_for_descriptors(
    descriptors: &[ExternalMcpLaunchDescriptor],
    network: &gatehouse_wire::NetworkAccess,
    policy: Option<&NetworkPolicy>,
) -> Result<(), CoreError> {
    for desc in descriptors {
        let url_str = match &desc.transport {
            gatehouse_wire::ExternalMcpTransport::Stdio { .. } => continue,
            gatehouse_wire::ExternalMcpTransport::StreamableHttp { url }
            | gatehouse_wire::ExternalMcpTransport::Sse { url } => url,
        };
        let url = gatehouse_wire::ensure_external_mcp_url_safe(url_str)
            .map_err(|_| CoreError::Unauthorized("external MCP URL failed SSRF validation"))?;
        match network {
            gatehouse_wire::NetworkAccess::Disabled | gatehouse_wire::NetworkAccess::Loopback => {
                return Err(CoreError::Unauthorized(
                    "external HTTP/SSE MCP servers are disallowed under disabled or loopback network access",
                ));
            }
            gatehouse_wire::NetworkAccess::Policy { .. } => {
                let Some(policy) = policy else {
                    return Err(CoreError::Unauthorized(
                        "missing resolved network policy for external HTTP/SSE MCP server",
                    ));
                };
                if !is_url_permitted_by_policy(&url, policy) {
                    return Err(CoreError::Unauthorized(
                        "external HTTP/SSE MCP destination is not permitted by session network policy",
                    ));
                }
            }
            gatehouse_wire::NetworkAccess::Unrestricted => {}
        }
    }
    Ok(())
}
