use std::collections::BTreeSet;
use std::sync::Arc;

use gatehouse_vault::{Access, LeaseRequest};
use gatehouse_wire::{
    CredentialDeliveryMode, CredentialPurpose, EgressAction, EgressPlacement, InjectionPlacement,
    PlaceholderFormat, ResolvedEgressBinding, RuntimeBackend, SessionId, SessionNetworkConfig,
    StartSessionEnvelope, TlsInspection,
};
use mochiba_egress_engine::{SessionCaBundle, compile_policy};
use mochiba_providers::{ProviderKind, SessionProvider, provider_egress_descriptor};
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError};

use super::rules::{ensure_provider_rule, mint_placeholder, resolve_git_ssh_recipient};

/// Resolved egress admission plan computed after machine selection and placement resolution.
pub(crate) struct ResolvedEgressPlan {
    pub direct_provider_credentials: Vec<LeaseRequest>,
    pub egress_bindings: Vec<ResolvedEgressBinding>,
    pub tier1_lease_requests: Vec<(usize, LeaseRequest)>,
    pub egress_credential_ids: Vec<String>,
    pub placement: EgressPlacement,
    pub gatehouse_ca: Option<Arc<SessionCaBundle>>,
}

/// Resolves credentialless profile/provider bindings, auto-synthesized rules, and Tier 2 CA.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub(crate) async fn prepare_session_egress(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    machine: &Machine,
    envelope: &StartSessionEnvelope,
    provider_credentials: Vec<LeaseRequest>,
    provider: Option<&SessionProvider>,
    network: &mut Option<SessionNetworkConfig>,
) -> Result<ResolvedEgressPlan, ServerError> {
    let session_id = envelope.request.session_id;
    let harness = envelope.request.harness;
    let placement = network
        .as_ref()
        .map_or(EgressPlacement::Auto, |cfg| cfg.placement);
    let access = Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    };

    let mut egress_bindings = Vec::new();
    let mut tier1_lease_requests = Vec::new();
    let mut egress_credential_ids = Vec::new();
    let mut seen_slots = BTreeSet::new();

    // 1. Resolve profile secret bindings configured for EgressInjected or SshProxy delivery.
    for binding in profile
        .secret_bindings
        .iter()
        .filter(|b| b.harnesses.contains(&harness))
    {
        if matches!(
            binding.delivery,
            CredentialDeliveryMode::DirectEnv | CredentialDeliveryMode::DirectAuthFile
        ) {
            continue;
        }
        let Some(net) = network.as_ref() else {
            return Err(ServerError::Unavailable);
        };
        let slot = binding
            .credential_slot
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or(ServerError::Invalid)?
            .to_owned();
        if !seen_slots.insert(slot.clone()) {
            return Err(ServerError::Invalid);
        }
        let record = server.vault()?.get(access, &binding.credential_id).await?;
        let env_name =
            (!binding.environment_name.is_empty()).then(|| binding.environment_name.clone());
        let (placeholder, ssh_public_key, purpose, recipient, lease_env) = match binding.delivery {
            CredentialDeliveryMode::EgressInjected { placeholder_format } => (
                Some(mint_placeholder(placeholder_format)?),
                None,
                CredentialPurpose::EgressInjection,
                format!("egress:{slot}"),
                env_name
                    .clone()
                    .unwrap_or_else(|| "EGRESS_INJECTION".to_owned()),
            ),
            CredentialDeliveryMode::SshProxy => {
                let recipient = resolve_git_ssh_recipient(
                    &record.metadata.allowed_deliveries,
                    &net.policy.rules,
                    &slot,
                )?;
                let pub_key = server
                    .vault()?
                    .resolve_ssh_public_key(access, &binding.credential_id)
                    .await?;
                (
                    None,
                    Some(pub_key),
                    CredentialPurpose::GitSshProxy,
                    recipient,
                    "GIT_SSH_PROXY".to_owned(),
                )
            }
            CredentialDeliveryMode::DirectEnv | CredentialDeliveryMode::DirectAuthFile => {
                unreachable!()
            }
        };
        let binding_index = egress_bindings.len();
        egress_bindings.push(ResolvedEgressBinding {
            credential_slot: slot,
            credential_id: binding.credential_id.clone(),
            credential_version: record.version,
            delivery: binding.delivery,
            environment_name: env_name,
            placeholder,
            extra_env: Vec::new(),
            ssh_public_key,
            lease: None,
        });
        egress_credential_ids.push(binding.credential_id.clone());
        if placement == EgressPlacement::Orchestrator {
            tier1_lease_requests.push((
                binding_index,
                LeaseRequest {
                    credential_id: binding.credential_id.clone(),
                    session_id,
                    environment_name: lease_env,
                    purpose,
                    recipient,
                    ttl_seconds: 300,
                },
            ));
        }
    }

    // 2. Upgrade AI provider API credentials to credentialless injection when policy/JIT warrants it.
    let mut direct_provider_credentials = Vec::new();
    let is_jit = machine.deployment_id.is_some()
        || machine.runtime_backend == Some(RuntimeBackend::Firemage);
    let should_inject_provider = network.as_ref().is_some_and(|net| {
        placement == EgressPlacement::Gatehouse
            || is_jit
            || net.policy.tls == TlsInspection::Intercept
            || net.policy.rules.iter().any(|rule| {
                rule.enabled && matches!(rule.action, EgressAction::InterceptAndInject { .. })
            })
    });
    let provider_kind = provider.and_then(|b| b.provider_kind);
    let base_descriptor = provider_kind.and_then(|kind| {
        provider_egress_descriptor(
            kind,
            envelope.request.options.provider_endpoint.as_ref(),
            envelope.request.options.provider_bedrock.as_ref(),
        )
    });

    for req in provider_credentials {
        if should_inject_provider
            && req.purpose == CredentialPurpose::HarnessEnvironment
            && let (Some(mut descriptor), Some(net)) = (base_descriptor.clone(), network.as_mut())
        {
            if !seen_slots.insert(descriptor.slot.clone()) {
                return Err(ServerError::Invalid);
            }
            let record = server.vault()?.get(access, &req.credential_id).await?;
            let (env_name, placeholder, extra_env) = if provider_kind == Some(ProviderKind::Bedrock)
            {
                if server
                    .vault()?
                    .is_bedrock_bearer_token(access, &req.credential_id)
                    .await?
                {
                    descriptor.placement = InjectionPlacement::Bearer;
                    descriptor.placeholder_format = PlaceholderFormat::BearerToken;
                    (
                        "AWS_BEARER_TOKEN_BEDROCK".to_owned(),
                        mint_placeholder(PlaceholderFormat::BearerToken)?,
                        Vec::new(),
                    )
                } else {
                    let access_ph = mint_placeholder(PlaceholderFormat::AwsAccessKey)?;
                    let secret_ph = mint_placeholder(PlaceholderFormat::Opaque)?;
                    (
                        "AWS_ACCESS_KEY_ID".to_owned(),
                        access_ph,
                        vec![("AWS_SECRET_ACCESS_KEY".to_owned(), secret_ph)],
                    )
                }
            } else {
                (
                    req.environment_name.clone(),
                    mint_placeholder(descriptor.placeholder_format)?,
                    Vec::new(),
                )
            };
            ensure_provider_rule(&mut net.policy.rules, &descriptor);
            let binding_index = egress_bindings.len();
            egress_bindings.push(ResolvedEgressBinding {
                credential_slot: descriptor.slot.clone(),
                credential_id: req.credential_id.clone(),
                credential_version: record.version,
                delivery: CredentialDeliveryMode::EgressInjected {
                    placeholder_format: descriptor.placeholder_format,
                },
                environment_name: Some(env_name),
                placeholder: Some(placeholder),
                extra_env,
                ssh_public_key: None,
                lease: None,
            });
            egress_credential_ids.push(req.credential_id.clone());
            if placement == EgressPlacement::Orchestrator {
                tier1_lease_requests.push((
                    binding_index,
                    LeaseRequest {
                        credential_id: req.credential_id,
                        session_id,
                        environment_name: req.environment_name,
                        purpose: CredentialPurpose::EgressInjection,
                        recipient: format!("egress:{}", descriptor.slot),
                        ttl_seconds: req.ttl_seconds,
                    },
                ));
            }
        } else {
            direct_provider_credentials.push(req);
        }
    }

    // 3. For Tier 2 Gatehouse placement, generate Session CA ONLY when TLS interception is needed.
    let gatehouse_ca = if placement == EgressPlacement::Gatehouse
        && let Some(net) = network.as_mut()
        && net.policy.is_tls_interception_required()
    {
        let ca =
            Arc::new(SessionCaBundle::generate(session_id).map_err(|_| ServerError::Unavailable)?);
        net.gatehouse_session_ca_pem = Some(ca.public_pem().to_owned());
        Some(ca)
    } else {
        None
    };

    Ok(ResolvedEgressPlan {
        direct_provider_credentials,
        egress_bindings,
        tier1_lease_requests,
        egress_credential_ids,
        placement,
        gatehouse_ca,
    })
}

/// Attaches Tier 1 leases to bindings and copies bindings into `SessionNetworkConfig`.
pub(crate) async fn attach_egress_leases(
    server: &Gatehouse,
    actor: &Principal,
    plan: &mut ResolvedEgressPlan,
    network: &mut Option<SessionNetworkConfig>,
) -> Result<(), ServerError> {
    if !plan.tier1_lease_requests.is_empty() {
        let requests: Vec<LeaseRequest> = plan
            .tier1_lease_requests
            .iter()
            .map(|(_, req)| req.clone())
            .collect();
        let leases = crate::secrets::session_leases(server, actor, requests).await?;
        for ((idx, _), lease) in std::mem::take(&mut plan.tier1_lease_requests)
            .into_iter()
            .zip(leases)
        {
            if let Some(binding) = plan.egress_bindings.get_mut(idx) {
                binding.lease = Some(lease);
            }
        }
    }
    if let Some(net) = network.as_mut() {
        net.egress_bindings.clone_from(&plan.egress_bindings);
    }
    Ok(())
}

/// Registers an admitted Tier 2 session in `GatehouseEgressRegistry` AFTER dispatch commits.
pub(crate) fn register_tier2_session(
    server: &Gatehouse,
    actor: &Principal,
    machine: &Machine,
    session_id: SessionId,
    plan: ResolvedEgressPlan,
    network: Option<&SessionNetworkConfig>,
) -> Result<(), ServerError> {
    server
        .egress_traffic
        .register_session_machine(session_id, machine.id.clone());
    if plan.placement == EgressPlacement::Gatehouse
        && let Some(net) = network
    {
        let compiled = compile_policy(net.policy.clone()).map_err(|_| ServerError::Invalid)?;
        let timeout = net.prompt_timeout_seconds.unwrap_or(60);
        server.egress_sessions.register_session(
            actor.actor_id,
            machine.id.clone(),
            session_id,
            compiled,
            plan.egress_bindings,
            plan.gatehouse_ca,
            net.policy.upstream_ca_pems.clone(),
            timeout,
            net.policy_label.clone(),
        );
    }
    Ok(())
}
