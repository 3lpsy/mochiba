use gatehouse_webui_api::{Document, Machine, Profile, Versioned};
use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandId, CredentialDeliveryMode, EgressAction, EgressPlacement,
    EnsureValid, HarnessOptions, NetworkAccess, NetworkPolicyDefinition, RuntimeCapability,
    ServiceProtocol, SessionId, StartSessionEnvelope, StartSessionRequest,
};
use std::collections::BTreeSet;

pub struct Selection {
    pub profile_id: String,
    pub harness: String,
    pub acp_agent_id: Option<String>,
    pub workspace: String,
    pub model: String,
    pub is_plan_requested: bool,
    pub approval_policy: Option<ApprovalPolicy>,
}
pub fn build(
    actor: ActorId,
    profiles: &[Document<Profile>],
    machines: &[Document<Machine>],
    selection: Selection,
) -> Result<(String, StartSessionEnvelope), String> {
    build_with_policies(actor, profiles, machines, None, selection)
}

pub fn build_with_policies(
    actor: ActorId,
    profiles: &[Document<Profile>],
    machines: &[Document<Machine>],
    policies: Option<&[Versioned<NetworkPolicyDefinition>]>,
    selection: Selection,
) -> Result<(String, StartSessionEnvelope), String> {
    let profile_id = selection.profile_id.clone();
    let envelope = build_request(actor, profiles, selection)?;
    let profile = profiles
        .iter()
        .find(|p| p.id == profile_id)
        .ok_or("Choose an available profile. Your previous selection is kept.")?;
    let required = required_capabilities(&profile.value, policies)?;
    let has_tunnels = !profile.value.tunnel_ids.is_empty();
    let is_network_policy = matches!(profile.value.runtime.network, NetworkAccess::Policy { .. });
    let eligible: Vec<_> = machines
        .iter()
        .filter(|m| {
            m.value.profile_id.to_string() == profile_id
                && !m.value.is_revoked
                && !m.value.is_draining
                && m.value.last_heartbeat > 0
        })
        .collect();
    let needs_isolation = required.contains(&RuntimeCapability::NetworkIsolation);
    let has_isolation = eligible.iter().any(|m| {
        m.value
            .capabilities
            .contains(&RuntimeCapability::NetworkIsolation)
    });
    let missing_reason = if has_tunnels
        && eligible.iter().all(|m| {
            !m.value
                .capabilities
                .contains(&RuntimeCapability::ServiceTunnels)
        }) {
        "No available orchestrator for this profile supports service tunnels."
    } else if needs_isolation && !eligible.is_empty() && !has_isolation {
        "No connected orchestrator for this profile advertises verified network isolation."
    } else if let Some(egress_reason) = missing_egress_capability_reason(&required, &eligible) {
        egress_reason
    } else if is_network_policy {
        "No available orchestrator for this profile satisfies the required network policy capabilities."
    } else if eligible.is_empty() {
        "No orchestrator is available for this profile."
    } else {
        "No available orchestrator for this profile satisfies the required runtime capabilities."
    };
    let capable: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|m| is_machine_capable(&m.value, &profile.value, policies, &required))
        .collect();
    let machine = if envelope.request.harness == gatehouse_wire::HarnessKind::Acp {
        let agent_id = envelope
            .request
            .options
            .acp_agent_id
            .as_deref()
            .unwrap_or_default();
        if capable.is_empty() {
            return Err(missing_reason.into());
        }
        capable
            .into_iter()
            .find(|m| m.value.acp_agents.iter().any(|agent| agent.id == agent_id))
            .ok_or_else(|| {
                format!(
                    "No available orchestrator for this profile exposes the ACP agent '{agent_id}'."
                )
            })?
    } else {
        capable.into_iter().next().ok_or(missing_reason)?
    };
    Ok((machine.id.clone(), envelope))
}

pub fn required_capabilities(
    profile: &Profile,
    policies: Option<&[Versioned<NetworkPolicyDefinition>]>,
) -> Result<BTreeSet<RuntimeCapability>, String> {
    let mut required = profile.runtime.required.clone();
    let mut policy_placement = None;
    if let NetworkAccess::Policy { id, revision } = &profile.runtime.network {
        // Fail closed when network policy metadata has not loaded or pinned revision is missing.
        let rows = policies.ok_or_else(|| {
            "Network policy details are not loaded yet. Wait a moment or retry configuration."
                .to_owned()
        })?;
        let policy = rows
            .iter()
            .find(|row| row.value.id == *id && row.revision == *revision)
            .ok_or_else(|| {
                "This profile references a network policy revision that is unavailable.".to_owned()
            })?;
        if !policy.value.enabled {
            return Err("This profile's network policy is disabled.".to_owned());
        }
        policy_placement = Some(policy.value.placement);
        required.insert(RuntimeCapability::HttpPolicy);
        required.insert(RuntimeCapability::DnsPolicy);
        match policy.value.placement {
            EgressPlacement::Gatehouse => {
                required.insert(RuntimeCapability::GatehouseEgressTunnel);
            }
            EgressPlacement::Orchestrator => {
                if policy.value.is_tls_interception_required() {
                    required.insert(RuntimeCapability::TlsInterception);
                }
                if policy.value.rules.iter().any(|rule| {
                    rule.enabled && matches!(rule.action, EgressAction::InterceptAndInject { .. })
                }) {
                    required.insert(RuntimeCapability::EgressCredentialInjection);
                }
            }
            EgressPlacement::Auto => {}
        }
        if policy.value.socks5_enabled {
            required.insert(RuntimeCapability::Socks5Proxy);
        }
        if policy
            .value
            .rules
            .iter()
            .any(|rule| rule.enabled && rule.matcher.protocol == ServiceProtocol::GitSsh)
        {
            required.insert(RuntimeCapability::GitSshProxy);
        }
    }
    if !matches!(
        policy_placement,
        Some(EgressPlacement::Gatehouse | EgressPlacement::Auto)
    ) && profile
        .secret_bindings
        .iter()
        .any(|b| matches!(b.delivery, CredentialDeliveryMode::EgressInjected { .. }))
    {
        required.insert(RuntimeCapability::EgressCredentialInjection);
    }
    if profile
        .secret_bindings
        .iter()
        .any(|b| matches!(b.delivery, CredentialDeliveryMode::SshProxy))
    {
        required.insert(RuntimeCapability::GitSshProxy);
    }
    if !profile.tunnel_ids.is_empty() {
        required.insert(RuntimeCapability::ServiceTunnels);
    }
    Ok(required)
}

/// Returns true when a machine satisfies base requirements and Auto egress placement options.
fn is_machine_capable(
    machine: &Machine,
    profile: &Profile,
    policies: Option<&[Versioned<NetworkPolicyDefinition>]>,
    required: &BTreeSet<RuntimeCapability>,
) -> bool {
    if !required.is_subset(&machine.capabilities) {
        return false;
    }
    let NetworkAccess::Policy { id, revision } = &profile.runtime.network else {
        return true;
    };
    let Some(policy) = policies
        .and_then(|rows| {
            rows.iter()
                .find(|r| r.value.id == *id && r.revision == *revision)
        })
        .map(|row| &row.value)
    else {
        return false;
    };
    if policy.placement != EgressPlacement::Auto {
        return true;
    }
    // Auto placement accepts either a Tier 2 Gatehouse tunnel worker or a Tier 1 local orchestrator.
    if machine
        .capabilities
        .contains(&RuntimeCapability::GatehouseEgressTunnel)
    {
        return true;
    }
    if policy.is_tls_interception_required()
        && !machine
            .capabilities
            .contains(&RuntimeCapability::TlsInterception)
    {
        return false;
    }
    let needs_inject =
        policy.rules.iter().any(|rule| {
            rule.enabled && matches!(rule.action, EgressAction::InterceptAndInject { .. })
        }) || profile
            .secret_bindings
            .iter()
            .any(|b| matches!(b.delivery, CredentialDeliveryMode::EgressInjected { .. }));
    !needs_inject
        || machine
            .capabilities
            .contains(&RuntimeCapability::EgressCredentialInjection)
}

fn missing_egress_capability_reason(
    required: &BTreeSet<RuntimeCapability>,
    eligible: &[&Document<Machine>],
) -> Option<&'static str> {
    if eligible.is_empty() {
        return None;
    }
    for (cap, message) in [
        (
            RuntimeCapability::GatehouseEgressTunnel,
            "No connected orchestrator supports Gatehouse zero-secret egress tunneling for this profile.",
        ),
        (
            RuntimeCapability::GitSshProxy,
            "No connected orchestrator supports filtered Git SSH proxying for this profile.",
        ),
        (
            RuntimeCapability::EgressCredentialInjection,
            "No connected orchestrator supports credentialless egress secret injection for this profile.",
        ),
        (
            RuntimeCapability::Socks5Proxy,
            "No connected orchestrator supports SOCKS5 egress proxying for this profile.",
        ),
    ] {
        if required.contains(&cap) && !eligible.iter().any(|m| m.value.capabilities.contains(&cap))
        {
            return Some(message);
        }
    }
    None
}

/// Returns inline eligibility guidance when connected orchestrators lack required isolation or policy capabilities.
pub fn eligibility_guidance(
    profile: &Profile,
    machines: &[Document<Machine>],
    policies: Option<&[Versioned<NetworkPolicyDefinition>]>,
) -> Option<&'static str> {
    let eligible: Vec<_> = machines
        .iter()
        .filter(|m| {
            m.value.profile_id == profile.id
                && !m.value.is_revoked
                && !m.value.is_draining
                && m.value.last_heartbeat > 0
        })
        .collect();
    if profile
        .runtime
        .required
        .contains(&RuntimeCapability::NetworkIsolation)
        && !eligible.iter().any(|m| {
            m.value
                .capabilities
                .contains(&RuntimeCapability::NetworkIsolation)
        })
    {
        return Some(
            "No connected orchestrator advertises verified network isolation for this profile.",
        );
    }
    if eligible.is_empty() {
        return None;
    }
    let required = required_capabilities(profile, policies).ok()?;
    if let Some(reason) = missing_egress_capability_reason(&required, &eligible) {
        return Some(reason);
    }
    (!eligible
        .iter()
        .any(|m| is_machine_capable(&m.value, profile, policies, &required)))
    .then_some(
        "No connected orchestrator satisfies the required runtime capabilities for this profile.",
    )
}

pub fn build_request(
    actor: ActorId,
    profiles: &[Document<Profile>],
    selection: Selection,
) -> Result<StartSessionEnvelope, String> {
    let profile = profiles
        .iter()
        .find(|p| p.id == selection.profile_id)
        .ok_or("Choose an available profile. Your previous selection is kept.")?;
    if !profile.value.enabled {
        return Err("This profile is disabled. Choose another profile.".into());
    }
    let harness = selection
        .harness
        .parse()
        .map_err(|_| "Choose a supported harness.")?;
    if !profile.value.harnesses.contains(&harness) {
        return Err("This profile does not allow the selected harness.".into());
    }
    let acp_agent_id = if harness == gatehouse_wire::HarnessKind::Acp {
        let id = selection
            .acp_agent_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or("Choose an allowed ACP agent.")?;
        if !profile.value.acp_agent_ids.contains(id) {
            return Err("This profile does not allow the selected ACP agent.".into());
        }
        Some(id.to_owned())
    } else {
        None
    };
    let workspace = if selection.workspace.trim().is_empty() {
        profile
            .value
            .workspace_roots
            .first()
            .cloned()
            .unwrap_or_default()
    } else {
        selection.workspace
    };
    let options = HarnessOptions {
        is_plan_requested: selection.is_plan_requested,
        runtime: profile.value.runtime.clone(),
        allowed_approval_policies: profile.value.approval_policies.clone(),
        model: (!selection.model.trim().is_empty()).then_some(selection.model),
        acp_agent_id,
        approval_policy: selection
            .approval_policy
            .or_else(|| default_policy(profile.value.approval_policies.iter().copied()))
            .unwrap_or(ApprovalPolicy::OnRequest),
        ..Default::default()
    };
    if options.is_plan_requested
        && harness == gatehouse_wire::HarnessKind::Claude
        && matches!(
            options.approval_policy,
            ApprovalPolicy::Never | ApprovalPolicy::Untrusted
        )
    {
        return Err(
            "Turn off Plan or choose permissions that allow Claude to ask before using tools."
                .into(),
        );
    }
    if !profile
        .value
        .approval_policies
        .contains(&options.approval_policy)
    {
        return Err("Choose permissions allowed by this profile.".into());
    }
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor,
            profile_id: profile.value.id,
            harness,
            workspace,
            execution: profile.value.execution.clone(),
            options,
            assets: profile.value.assets.clone(),
            allowed_actions: profile.value.allowed_actions.clone(),
        },
    };
    envelope.ensure_valid().map_err(|e| e.to_string())?;
    Ok(envelope)
}

/// Prefer Full Access only when granted; preserve the order of restricted choices.
pub fn default_policy(
    policies: impl IntoIterator<Item = ApprovalPolicy>,
) -> Option<ApprovalPolicy> {
    let mut selected = None;
    for policy in policies {
        if policy == ApprovalPolicy::FullAccess {
            return Some(policy);
        }
        if policy != ApprovalPolicy::Auto && selected.is_none() {
            selected = Some(policy);
        }
    }
    selected
}

#[cfg(test)]
#[path = "session_launch/tests.rs"]
mod tests;
