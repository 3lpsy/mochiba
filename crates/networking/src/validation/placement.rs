use gatehouse_wire::{
    CredentialDeliveryMode, EgressAction, EgressPlacement, NetworkPolicyDefinition, RuntimeBackend,
    RuntimeCapability, ServiceProtocol, TunnelDefinition, TunnelRoute,
};
use mochiba_state::{Machine, Profile, ServerError};
use std::collections::BTreeSet;

/// Resolves concrete `Orchestrator` vs `Gatehouse` egress placement for a policy and machine.
pub(super) fn resolve_placement(
    policy: &NetworkPolicyDefinition,
    tunnels: &[TunnelDefinition],
    profile: &Profile,
    machine: &Machine,
) -> Result<EgressPlacement, ServerError> {
    let is_jit_or_firemage = machine.deployment_id.is_some()
        || machine.runtime_backend == Some(RuntimeBackend::Firemage);
    let has_gatehouse_tunnel = tunnels.iter().any(|t| t.route == TunnelRoute::Gatehouse);
    let has_isolation = machine
        .capabilities
        .contains(&RuntimeCapability::NetworkIsolation);
    let has_gatehouse_tunnel_cap = machine
        .capabilities
        .contains(&RuntimeCapability::GatehouseEgressTunnel);
    let needs_injection = is_credential_injection_required(policy, profile);

    match policy.placement {
        EgressPlacement::Gatehouse => Ok(EgressPlacement::Gatehouse),
        EgressPlacement::Orchestrator => {
            // JIT workers and Firemage VMs must never hold Tier 1 secrets or Session CA keys.
            if is_jit_or_firemage {
                return Err(ServerError::Unavailable);
            }
            Ok(EgressPlacement::Orchestrator)
        }
        EgressPlacement::Auto => {
            if is_jit_or_firemage || has_gatehouse_tunnel {
                return Ok(EgressPlacement::Gatehouse);
            }
            if !has_isolation {
                if has_gatehouse_tunnel_cap {
                    return Ok(EgressPlacement::Gatehouse);
                }
                if needs_injection {
                    return Err(ServerError::Unavailable);
                }
                return Ok(EgressPlacement::Orchestrator);
            }
            if needs_injection
                && !machine
                    .capabilities
                    .contains(&RuntimeCapability::EgressCredentialInjection)
                && has_gatehouse_tunnel_cap
            {
                return Ok(EgressPlacement::Gatehouse);
            }
            Ok(EgressPlacement::Orchestrator)
        }
    }
}

pub(super) fn required_capabilities_for_placement(
    policy: &NetworkPolicyDefinition,
    tunnels: &[TunnelDefinition],
    profile: &Profile,
    placement: EgressPlacement,
) -> BTreeSet<RuntimeCapability> {
    let mut required =
        BTreeSet::from([RuntimeCapability::HttpPolicy, RuntimeCapability::DnsPolicy]);
    let needs_injection = is_credential_injection_required(policy, profile);
    match placement {
        EgressPlacement::Gatehouse => {
            required.insert(RuntimeCapability::GatehouseEgressTunnel);
        }
        EgressPlacement::Orchestrator | EgressPlacement::Auto => {
            if policy.is_tls_interception_required() {
                required.insert(RuntimeCapability::TlsInterception);
            }
            if needs_injection {
                required.insert(RuntimeCapability::NetworkIsolation);
                required.insert(RuntimeCapability::EgressCredentialInjection);
            } else if policy.placement == EgressPlacement::Orchestrator {
                required.insert(RuntimeCapability::NetworkIsolation);
            }
        }
    }
    if policy.socks5_enabled {
        required.insert(RuntimeCapability::Socks5Proxy);
    }
    if is_git_ssh_required(policy, profile) {
        required.insert(RuntimeCapability::GitSshProxy);
    }
    if tunnels.iter().any(|t| t.route == TunnelRoute::Orchestrator) {
        required.insert(RuntimeCapability::ServiceTunnels);
    }
    if tunnels.iter().any(|t| t.route == TunnelRoute::Gatehouse) {
        required.insert(RuntimeCapability::GatehouseEgressTunnel);
    }
    required
}

pub(super) fn is_credential_injection_required(
    policy: &NetworkPolicyDefinition,
    profile: &Profile,
) -> bool {
    policy
        .rules
        .iter()
        .any(|rule| rule.enabled && matches!(rule.action, EgressAction::InterceptAndInject { .. }))
        || profile.secret_bindings.iter().any(|binding| {
            matches!(
                binding.delivery,
                CredentialDeliveryMode::EgressInjected { .. } | CredentialDeliveryMode::SshProxy
            )
        })
}

pub(super) fn is_git_ssh_required(policy: &NetworkPolicyDefinition, profile: &Profile) -> bool {
    policy.rules.iter().any(|rule| {
        rule.enabled
            && (rule.matcher.protocol == ServiceProtocol::GitSsh || rule.matcher.git_ssh.is_some())
    }) || profile
        .secret_bindings
        .iter()
        .any(|binding| binding.delivery == CredentialDeliveryMode::SshProxy)
}
