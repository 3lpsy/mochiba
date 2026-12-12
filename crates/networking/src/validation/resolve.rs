use super::checks::{
    active_network_policy, ensure_tunnel, ensure_tunnel_destination, load_profile_tunnels,
};
use super::placement::{
    is_credential_injection_required, is_git_ssh_required, required_capabilities_for_placement,
    resolve_placement,
};
use gatehouse_wire::{
    ActorId, EgressPlacement, NetworkAccess, NetworkPolicyDefinition, RuntimeCapability,
    ServiceGrant, SessionId, SessionNetworkConfig, TunnelDefinition, TunnelRoute,
};
use mochiba_state::{Gatehouse, Machine, Profile, ServerError};
use std::collections::BTreeSet;
use std::future::Future;

const SERVICE_GRANT_TTL_MS: u64 = 82_800_000;

pub trait NetworkValidation {
    fn is_network_access_narrowing(
        &self,
        revision: Option<u64>,
        next: &Profile,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
    fn ensure_profile_network(
        &self,
        profile: &Profile,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn ensure_profile_network_launch(
        &self,
        profile: &Profile,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn resolve_profile_network_for_machine(
        &self,
        profile: &Profile,
        machine: &Machine,
    ) -> impl Future<Output = Result<Option<SessionNetworkConfig>, ServerError>> + Send;
    fn resolve_session_network_for_machine(
        &self,
        profile: &Profile,
        machine: &Machine,
        owner_id: ActorId,
        session_id: SessionId,
    ) -> impl Future<Output = Result<Option<SessionNetworkConfig>, ServerError>> + Send;
    fn profile_required_network_capabilities(
        &self,
        profile: &Profile,
    ) -> impl Future<Output = Result<BTreeSet<RuntimeCapability>, ServerError>> + Send;
    fn ensure_profile_network_machine(
        &self,
        profile: &Profile,
        machine: &Machine,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl NetworkValidation for Gatehouse {
    async fn is_network_access_narrowing(
        &self,
        revision: Option<u64>,
        next: &Profile,
    ) -> Result<bool, ServerError> {
        let Some(document) = self.store.get("profiles", &next.id.to_string()).await? else {
            return Ok(false);
        };
        if Some(document.revision) != revision {
            return Ok(false);
        }
        let previous: Profile =
            serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
        if (!previous.enabled && next.enabled)
            || !next.tunnel_ids.is_subset(&previous.tunnel_ids)
            || (previous.enabled == next.enabled && previous.tunnel_ids == next.tunnel_ids)
        {
            return Ok(false);
        }
        let mut comparable = next.clone();
        comparable.enabled = previous.enabled;
        comparable.tunnel_ids.clone_from(&previous.tunnel_ids);
        Ok(
            serde_json::to_value(comparable).map_err(|_| ServerError::Invalid)?
                == serde_json::to_value(previous).map_err(|_| ServerError::Unavailable)?,
        )
    }

    async fn ensure_profile_network(&self, profile: &Profile) -> Result<(), ServerError> {
        if profile.tunnel_ids.len() > 64 {
            return Err(ServerError::Invalid);
        }
        let policy = if let NetworkAccess::Policy { id, revision } = &profile.runtime.network {
            Some((active_network_policy(self, id, *revision).await?, *revision))
        } else {
            None
        };
        for id in &profile.tunnel_ids {
            mochiba_state::service::ensure_name(id)?;
            let (_, tunnel): (_, TunnelDefinition) = self.document("network_tunnels", id).await?;
            ensure_tunnel(&tunnel)?;
            if !tunnel.enabled || !tunnel.allowed_profiles.contains(&profile.id) {
                return Err(ServerError::Forbidden);
            }
            let Some((policy, revision)) = &policy else {
                return Err(ServerError::Invalid);
            };
            if tunnel.policy_id != policy.id || tunnel.policy_revision != *revision {
                return Err(ServerError::Forbidden);
            }
            ensure_tunnel_destination(policy, *revision, &tunnel)?;
        }
        Ok(())
    }

    async fn ensure_profile_network_launch(&self, profile: &Profile) -> Result<(), ServerError> {
        self.ensure_profile_network(profile).await?;
        // Catalog configuration does not install a trusted runtime dispatcher or network boundary.
        if matches!(profile.runtime.network, NetworkAccess::Policy { .. })
            || !profile.tunnel_ids.is_empty()
        {
            tracing::warn!(target: "gatehouse_server::networking::validation", profile_id=%profile.id,reason="network_dispatch_unavailable","profile launch rejected: trusted network enforcement is not connected");
            return Err(ServerError::Unavailable);
        }
        Ok(())
    }

    async fn resolve_profile_network_for_machine(
        &self,
        profile: &Profile,
        machine: &Machine,
    ) -> Result<Option<SessionNetworkConfig>, ServerError> {
        let Some((policy_def, revision, _tunnels, placement)) =
            resolve_validated_network(self, profile, machine).await?
        else {
            return Ok(None);
        };
        Ok(Some(SessionNetworkConfig {
            policy: policy_def.resolve(revision),
            policy_label: Some(policy_def.label),
            grants: Vec::new(),
            prompt_timeout_seconds: None,
            placement,
            gatehouse_session_ca_pem: None,
            egress_bindings: Vec::new(),
        }))
    }

    async fn resolve_session_network_for_machine(
        &self,
        profile: &Profile,
        machine: &Machine,
        owner_id: ActorId,
        session_id: SessionId,
    ) -> Result<Option<SessionNetworkConfig>, ServerError> {
        let Some((policy_def, revision, tunnels, placement)) =
            resolve_validated_network(self, profile, machine).await?
        else {
            return Ok(None);
        };
        let expires_at_unix_ms =
            mochiba_state::service::now_ms().saturating_add(SERVICE_GRANT_TTL_MS);
        let grants = tunnels
            .into_iter()
            .map(|tunnel| ServiceGrant {
                id: tunnel.id,
                owner_id,
                session_id,
                policy_id: tunnel.policy_id,
                policy_revision: tunnel.policy_revision,
                host: tunnel.host,
                port: tunnel.port,
                protocol: tunnel.protocol,
                route: tunnel.route,
                expires_at_unix_ms,
            })
            .collect();
        Ok(Some(SessionNetworkConfig {
            policy: policy_def.resolve(revision),
            policy_label: Some(policy_def.label),
            grants,
            prompt_timeout_seconds: None,
            placement,
            gatehouse_session_ca_pem: None,
            egress_bindings: Vec::new(),
        }))
    }

    async fn profile_required_network_capabilities(
        &self,
        profile: &Profile,
    ) -> Result<BTreeSet<RuntimeCapability>, ServerError> {
        let tunnels = load_profile_tunnels(self, profile).await?;
        let NetworkAccess::Policy { id, revision } = &profile.runtime.network else {
            if !tunnels.is_empty() {
                return Err(ServerError::Invalid);
            }
            return Ok(BTreeSet::new());
        };
        let policy_def = active_network_policy(self, id, *revision).await?;
        let mut required =
            BTreeSet::from([RuntimeCapability::HttpPolicy, RuntimeCapability::DnsPolicy]);
        if policy_def.placement == EgressPlacement::Gatehouse
            || tunnels.iter().any(|t| t.route == TunnelRoute::Gatehouse)
        {
            required.insert(RuntimeCapability::GatehouseEgressTunnel);
        } else if policy_def.placement == EgressPlacement::Orchestrator {
            required.insert(RuntimeCapability::NetworkIsolation);
            if policy_def.is_tls_interception_required() {
                required.insert(RuntimeCapability::TlsInterception);
            }
            if is_credential_injection_required(&policy_def, profile) {
                required.insert(RuntimeCapability::EgressCredentialInjection);
            }
        }
        if policy_def.socks5_enabled {
            required.insert(RuntimeCapability::Socks5Proxy);
        }
        if is_git_ssh_required(&policy_def, profile) {
            required.insert(RuntimeCapability::GitSshProxy);
        }
        if tunnels.iter().any(|t| t.route == TunnelRoute::Orchestrator) {
            required.insert(RuntimeCapability::ServiceTunnels);
        }
        Ok(required)
    }

    async fn ensure_profile_network_machine(
        &self,
        profile: &Profile,
        machine: &Machine,
    ) -> Result<(), ServerError> {
        let _ = resolve_validated_network(self, profile, machine).await?;
        Ok(())
    }
}

async fn resolve_validated_network(
    server: &Gatehouse,
    profile: &Profile,
    machine: &Machine,
) -> Result<
    Option<(
        NetworkPolicyDefinition,
        u64,
        Vec<TunnelDefinition>,
        EgressPlacement,
    )>,
    ServerError,
> {
    server.ensure_profile_network(profile).await?;
    let tunnels = load_profile_tunnels(server, profile).await?;
    let NetworkAccess::Policy { id, revision } = &profile.runtime.network else {
        return Ok(None);
    };
    let policy_def = active_network_policy(server, id, *revision).await?;
    let placement = resolve_placement(&policy_def, &tunnels, profile, machine)?;
    let required = required_capabilities_for_placement(&policy_def, &tunnels, profile, placement);
    if !required.is_subset(&machine.capabilities) {
        tracing::warn!(
            target: "gatehouse_server::networking::validation",
            profile_id = %profile.id,
            machine_id = %machine.id,
            policy_id = %policy_def.id,
            reason = "network_capabilities_missing",
            "profile launch rejected: selected orchestrator lacks required network policy capabilities"
        );
        return Err(ServerError::Unavailable);
    }
    Ok(Some((policy_def, *revision, tunnels, placement)))
}
