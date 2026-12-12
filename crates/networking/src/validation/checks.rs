use gatehouse_wire::{
    DestinationPattern, EnsureValid, NetworkPolicyDefinition, NetworkRule, ServiceProtocol,
    TunnelDefinition,
};
use mochiba_state::{Gatehouse, Profile, ServerError};

pub(crate) fn ensure_definition(value: &NetworkPolicyDefinition) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(&value.id)?;
    ensure_label(&value.label)?;
    let resolved = value.resolve(1);
    resolved.ensure_valid().map_err(|_| ServerError::Invalid)?;
    mochiba_egress_engine::compile_policy(resolved).map_err(|_| ServerError::Invalid)?;
    Ok(())
}

pub(crate) fn ensure_tunnel(value: &TunnelDefinition) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(&value.id)?;
    mochiba_state::service::ensure_name(&value.policy_id)?;
    ensure_label(&value.label)?;
    ensure_destination(&value.host, value.port, value.protocol)?;
    if value.policy_revision == 0 || value.allowed_profiles.len() > 128 {
        return Err(ServerError::Invalid);
    }
    for id in &value.allowed_profiles {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
    }
    Ok(())
}

fn ensure_label(label: &str) -> Result<(), ServerError> {
    if label.trim().is_empty() || label.len() > 256 || label.chars().any(char::is_control) {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

pub(crate) fn ensure_destination(
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
) -> Result<(), ServerError> {
    let destination = host.parse().map_or_else(
        |_| DestinationPattern::Host { name: host.into() },
        |address| DestinationPattern::Ip { address },
    );
    NetworkRule {
        destination,
        protocol,
        ports: vec![port],
    }
    .ensure_valid()
    .map_err(|_| ServerError::Invalid)
}

pub(crate) async fn active_network_policy(
    server: &Gatehouse,
    id: &str,
    revision: u64,
) -> Result<NetworkPolicyDefinition, ServerError> {
    mochiba_state::service::ensure_name(id)?;
    let (document, value): (_, NetworkPolicyDefinition) =
        server.document("network_policies", id).await?;
    if revision == 0 || document.revision != revision {
        return Err(ServerError::Conflict);
    }
    ensure_definition(&value)?;
    if !value.enabled {
        return Err(ServerError::Forbidden);
    }
    Ok(value)
}

pub(crate) fn ensure_tunnel_destination(
    policy: &NetworkPolicyDefinition,
    revision: u64,
    tunnel: &TunnelDefinition,
) -> Result<(), ServerError> {
    orch_network::PolicyEvaluator::new(policy.resolve(revision))
        .map_err(|_| ServerError::Invalid)?
        .ensure_destination_allowed(&tunnel.host, tunnel.port, tunnel.protocol)
        .map_err(|_| ServerError::Forbidden)
}

pub(super) async fn load_profile_tunnels(
    server: &Gatehouse,
    profile: &Profile,
) -> Result<Vec<TunnelDefinition>, ServerError> {
    let mut tunnels = Vec::with_capacity(profile.tunnel_ids.len());
    for id in &profile.tunnel_ids {
        mochiba_state::service::ensure_name(id)?;
        let (_, tunnel): (_, TunnelDefinition) = server.document("network_tunnels", id).await?;
        ensure_tunnel(&tunnel)?;
        tunnels.push(tunnel);
    }
    Ok(tunnels)
}
