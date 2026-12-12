use gatehouse_wire::{
    EgressAction, EgressPlacement, EnsureValid, ExecutionTarget, NetworkAccess,
    StartSessionEnvelope, TunnelRoute,
};
use orch_network::PolicyEvaluator;

use super::super::services::SessionNetwork;
use crate::CoreError;

#[allow(clippy::too_many_lines)]
pub(in crate::manager) fn ensure_network_assignment(
    envelope: &StartSessionEnvelope,
    network: Option<&SessionNetwork>,
    is_manager_service_tunnels_enabled: bool,
) -> Result<(), CoreError> {
    match (&envelope.request.options.runtime.network, network) {
        (NetworkAccess::Policy { id, revision }, Some(net)) => {
            net.config.ensure_valid()?;
            if net.config.policy.id != *id || net.config.policy.revision != *revision {
                return Err(CoreError::Unauthorized(
                    "network policy does not match session request",
                ));
            }
            if net.is_service_tunnels_enabled && !is_manager_service_tunnels_enabled {
                return Err(CoreError::Unauthorized(
                    "service tunnels are not enabled on this orchestrator",
                ));
            }
            let is_tier2 = net.config.placement == EgressPlacement::Gatehouse;
            let has_orch_grants = net
                .config
                .grants
                .iter()
                .any(|g| g.route == TunnelRoute::Orchestrator);
            let has_gh_grants = net
                .config
                .grants
                .iter()
                .any(|g| g.route == TunnelRoute::Gatehouse);
            if has_orch_grants
                && (!net.is_service_tunnels_enabled
                    || !is_manager_service_tunnels_enabled
                    || !matches!(envelope.request.execution, ExecutionTarget::Local { .. }))
            {
                return Err(CoreError::Unauthorized(
                    "orchestrator service tunnel grants require local runtime with service_tunnels",
                ));
            }
            if has_gh_grants && !is_tier2 {
                return Err(CoreError::Unauthorized(
                    "Gatehouse-routed tunnel grants require Tier 2 Gatehouse egress placement",
                ));
            }
            if !net.config.grants.is_empty() {
                let evaluator = PolicyEvaluator::new(net.config.policy.clone())?;
                for grant in &net.config.grants {
                    if grant.owner_id != envelope.request.owner_id
                        || grant.session_id != envelope.request.session_id
                        || grant.policy_id != net.config.policy.id
                        || grant.policy_revision != net.config.policy.revision
                    {
                        return Err(CoreError::Unauthorized(
                            "service tunnel grant does not match session scope",
                        ));
                    }
                    evaluator
                        .ensure_destination_allowed(&grant.host, grant.port, grant.protocol)
                        .map_err(|_| {
                            CoreError::Unauthorized(
                                "service tunnel grant destination is not allowed by policy",
                            )
                        })?;
                }
            }
            if is_tier2 {
                if net
                    .config
                    .egress_bindings
                    .iter()
                    .any(|binding| binding.lease.is_some())
                {
                    return Err(CoreError::Unauthorized(
                        "Tier 2 Gatehouse egress sessions must not carry worker credential leases",
                    ));
                }
                let egress = net.egress.as_ref();
                if !egress
                    .is_some_and(|e| e.is_gatehouse_tunnel_enabled && e.tunnel_transport.is_some())
                {
                    return Err(CoreError::Unauthorized(
                        "Gatehouse egress tunnel is not enabled on this orchestrator",
                    ));
                }
            } else {
                if net.config.policy.is_tls_interception_required()
                    && !net.is_tls_interception_enabled
                {
                    return Err(CoreError::Unauthorized(
                        "TLS interception is not enabled on this orchestrator",
                    ));
                }
                let needs_injection = !net.config.egress_bindings.is_empty()
                    || net.config.policy.rules.iter().any(|r| {
                        r.enabled && matches!(r.action, EgressAction::InterceptAndInject { .. })
                    });
                if needs_injection
                    && !net
                        .egress
                        .as_ref()
                        .is_some_and(|e| e.is_egress_injection_enabled)
                {
                    return Err(CoreError::Unauthorized(
                        "egress credential injection is not enabled on this orchestrator",
                    ));
                }
            }
            if net.bind_address.is_unspecified() || net.bind_address.is_multicast() {
                return Err(CoreError::Unauthorized(
                    "proxy bind address must be a specific unicast IP",
                ));
            }
            match envelope.request.execution {
                ExecutionTarget::Local { .. } => Ok(()),
                ExecutionTarget::Bwrap if net.bind_address.is_loopback() => Ok(()),
                ExecutionTarget::Firemage if is_tier2 => Ok(()),
                ExecutionTarget::Docker { .. }
                | ExecutionTarget::Podman { .. }
                | ExecutionTarget::Kubernetes { .. }
                | ExecutionTarget::Libvirt { .. }
                | ExecutionTarget::Firecracker { .. }
                    if !net.bind_address.is_loopback() =>
                {
                    Ok(())
                }
                _ => Err(CoreError::Unauthorized(
                    "network policy proxy is incompatible with the execution target",
                )),
            }
        }
        (_, Some(_)) => Err(CoreError::Unauthorized(
            "unexpected network policy for non-policy session",
        )),
        (_, None) => Ok(()),
    }
}
