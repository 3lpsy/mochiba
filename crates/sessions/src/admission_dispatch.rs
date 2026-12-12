use std::collections::BTreeMap;

use gatehouse_wire::{
    CachedSkill, EnsureValid, ExternalMcpServer, RemoteAssetDescriptor, SessionAgentToolOverride,
    SessionNetworkConfig, StartSessionEnvelope,
};
use mochiba_agent_tools_store::{AgentToolPolicyService as _, AgentToolTokens as _};
use mochiba_networking::NetworkValidation as _;
use mochiba_providers::ProviderLaunch as _;
use mochiba_skills::SkillService as _;
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord, streams::CatalogSignal,
};
use mochiba_workers::WorkerAdmission as _;
use mochiba_workspaces::WorkspaceAdmissionService as _;

use crate::{
    SessionPreparation as _, SessionSecrets as _,
    admission_checks::{ensure_retry, ensure_start_actor, merge_credentials, preflight_on_attach},
    admission_mcp::{
        assemble_external_mcp_descriptors, ensure_persisted_external_mcp_still_approved,
        resolve_external_mcp_plan,
    },
    admission_records::{
        dispatch_prepared_session, prepare_assignment_machine, prepare_session_record,
        preparing_record, start_assignment,
    },
    egress::{attach_egress_leases, prepare_session_egress, register_tier2_session},
    policy::ensure_profile_with_binding,
    secrets::session_leases,
};

struct SessionPlan {
    envelope: StartSessionEnvelope,
    profile_credentials: Vec<gatehouse_vault::LeaseRequest>,
    remote_assets: Vec<RemoteAssetDescriptor>,
    remote_asset_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    external_mcp_servers: Vec<ExternalMcpServer>,
    external_mcp_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    inline_catalog_asset_count: usize,
    override_change: Option<gatehouse_store::Change>,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_configured_session(
    server: &Gatehouse,
    actor: &Principal,
    machine_id: &str,
    mut envelope: StartSessionEnvelope,
    credentials: Vec<gatehouse_vault::LeaseRequest>,
    provider: Option<mochiba_providers::SessionProvider>,
    workspace: Option<mochiba_workspaces::WorkspaceStart>,
    agent_tools_override: Option<SessionAgentToolOverride>,
) -> Result<(), ServerError> {
    ensure_start_actor(actor, &envelope, &credentials)?;
    let prefetched_assets = match preflight_on_attach(
        server,
        actor,
        &envelope,
        provider.as_ref(),
        workspace.as_ref(),
    )
    .await?
    {
        Some(preflight_profile) => {
            server
                .fetch_on_attach_assets(actor, &preflight_profile, envelope.request.harness)
                .await?
        }
        None => BTreeMap::new(),
    };
    let owner_id = envelope.request.owner_id;
    let session_id = envelope.request.session_id;
    let dispatched = {
        let _guard = server.mutation.lock().await;
        let binding_id = envelope.request.session_id.to_string();
        server
            .ensure_session_binding(&binding_id, provider.as_ref())
            .await?;
        let (_, profile): (_, Profile) = server
            .document("profiles", &envelope.request.profile_id.to_string())
            .await?;
        server.ensure_profile_network(&profile).await?;
        let workspace = server
            .prepare_workspace_admission(
                actor,
                &profile,
                &mut envelope,
                machine_id,
                workspace.as_ref(),
            )
            .await?;
        let machine_id = workspace.machine_id.as_str();
        ensure_profile_with_binding(&profile, &envelope, workspace.binding.as_ref())?;
        let existing = server.store.get("sessions", &binding_id).await?;
        let Some(plan) = resolve_session_plan(
            server,
            actor,
            &profile,
            existing.as_ref(),
            envelope,
            machine_id,
            &credentials,
            &prefetched_assets,
            agent_tools_override.as_ref(),
        )
        .await?
        else {
            return Ok(());
        };
        let (machine_revision, machine, network) =
            prepare_assignment_machine(server, machine_id, &profile, &plan.envelope).await?;
        server
            .ensure_worker_assignment(&machine, actor, plan.envelope.request.session_id)
            .await?;
        lease_and_dispatch_session(
            server,
            actor,
            &profile,
            plan,
            machine,
            machine_revision,
            credentials,
            existing.as_ref().map(|record| record.revision),
            provider.as_ref(),
            workspace,
            network,
            agent_tools_override.as_ref(),
        )
        .await?;
        server.changed.notify_waiters();
        true
    };
    if dispatched {
        server
            .streams
            .publish_catalog(owner_id, CatalogSignal::Upsert { session_id });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn resolve_session_plan(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    existing: Option<&gatehouse_store::Document>,
    mut envelope: StartSessionEnvelope,
    machine_id: &str,
    credentials: &[gatehouse_vault::LeaseRequest],
    prefetched_assets: &BTreeMap<String, CachedSkill>,
    agent_tools_override: Option<&SessionAgentToolOverride>,
) -> Result<Option<SessionPlan>, ServerError> {
    if let Some(existing) = existing {
        let session: SessionRecord =
            serde_json::from_value(existing.value.clone()).map_err(|_| ServerError::Unavailable)?;
        ensure_retry(&session, &envelope, machine_id, credentials)?;
        let prior_override = server
            .session_agent_tool_override(envelope.request.session_id)
            .await?;
        if prior_override.as_ref() != agent_tools_override {
            return Err(ServerError::Conflict);
        }
        if session.status != "preparing" {
            return Ok(None);
        }
        ensure_persisted_external_mcp_still_approved(server, &session.external_mcp_servers).await?;
        return Ok(Some(SessionPlan {
            envelope: session.start,
            profile_credentials: session.profile_credential_requests,
            remote_assets: session.remote_assets,
            remote_asset_credential_requests: session.remote_asset_credential_requests,
            external_mcp_servers: session.external_mcp_servers,
            external_mcp_credential_requests: session.external_mcp_credential_requests,
            inline_catalog_asset_count: session.inline_catalog_asset_count,
            override_change: None,
        }));
    }
    let override_change = match agent_tools_override {
        Some(patch) => Some(server.prepare_initial_override_change(
            envelope.request.session_id,
            profile,
            patch,
        )?),
        None => None,
    };
    let profile_credentials = server
        .profile_secret_requests(
            actor,
            profile,
            envelope.request.harness,
            envelope.request.session_id,
        )
        .await?;
    let (external_mcp_servers, external_mcp_credential_requests) =
        resolve_external_mcp_plan(server, profile, &envelope).await?;
    let resolved = server
        .resolve_profile_assets(profile, envelope.request.session_id, prefetched_assets)
        .await?;
    let inline_catalog_asset_count = resolved.inline_assets.len();
    envelope.request.assets.extend(resolved.inline_assets);
    envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
    Ok(Some(SessionPlan {
        envelope,
        profile_credentials,
        remote_assets: resolved.remote_assets,
        remote_asset_credential_requests: resolved.credential_requests,
        external_mcp_servers,
        external_mcp_credential_requests,
        inline_catalog_asset_count,
        override_change,
    }))
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn lease_and_dispatch_session(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    plan: SessionPlan,
    machine: Machine,
    machine_revision: u64,
    credentials: Vec<gatehouse_vault::LeaseRequest>,
    existing_revision: Option<u64>,
    provider: Option<&mochiba_providers::SessionProvider>,
    workspace: mochiba_workspaces::WorkspaceAdmission,
    mut network: Option<SessionNetworkConfig>,
    agent_tools_override: Option<&SessionAgentToolOverride>,
) -> Result<(), ServerError> {
    let original_credentials = credentials.clone();
    let mut egress_plan = prepare_session_egress(
        server,
        actor,
        profile,
        &machine,
        &plan.envelope,
        credentials,
        provider,
        &mut network,
    )
    .await?;
    let all_credentials = merge_credentials(
        &egress_plan.direct_provider_credentials,
        &plan.profile_credentials,
        plan.envelope.request.session_id,
    )?;
    authorize_remote_asset_deliveries(server, actor, &plan).await?;
    let owner_auth_epoch = load_owner_auth_epoch(server, plan.envelope.actor_id).await?;
    let mut session = preparing_record(
        &plan.envelope,
        &machine.id,
        original_credentials,
        plan.profile_credentials,
        plan.remote_assets.clone(),
        plan.remote_asset_credential_requests,
        plan.external_mcp_servers.clone(),
        plan.external_mcp_credential_requests.clone(),
        plan.inline_catalog_asset_count,
        owner_auth_epoch,
        egress_plan.placement,
        egress_plan.egress_credential_ids.clone(),
    );
    let revision = prepare_session_record(
        server,
        &session,
        existing_revision,
        provider,
        workspace.changes,
    )
    .await?;
    let (leases, external_mcp_servers) = mint_and_assemble_leases(
        server,
        actor,
        &session,
        revision,
        workspace.binding.is_some(),
        all_credentials,
        plan.external_mcp_servers,
        plan.external_mcp_credential_requests,
    )
    .await?;
    attach_egress_leases(server, actor, &mut egress_plan, &mut network).await?;
    session.status = "pending".into();
    let mut tool_changes = Vec::new();
    if let Some(change) = plan.override_change {
        tool_changes.push(change);
    }
    let agent_tools = match server
        .prepare_session_tool_grant(&session, profile, agent_tools_override)
        .await?
    {
        Some((grant, change)) => {
            tool_changes.push(change);
            Some(grant)
        }
        None => None,
    };
    let session_id = plan.envelope.request.session_id;
    let network_snapshot = network.clone();
    let message = start_assignment(
        server,
        &machine,
        plan.envelope,
        leases,
        plan.remote_assets,
        workspace.binding,
        network,
        agent_tools,
        external_mcp_servers,
    )
    .await?;
    dispatch_prepared_session(
        server,
        &session,
        revision,
        &machine,
        machine_revision,
        &message,
        tool_changes,
    )
    .await?;
    register_tier2_session(
        server,
        actor,
        &machine,
        session_id,
        egress_plan,
        network_snapshot.as_ref(),
    )
}

async fn authorize_remote_asset_deliveries(
    server: &Gatehouse,
    actor: &Principal,
    plan: &SessionPlan,
) -> Result<(), ServerError> {
    // Authorize asset credentials server-side; never release raw upstream tokens to workers.
    for req in &plan.remote_asset_credential_requests {
        server
            .vault()?
            .ensure_asset_delivery_authorized(
                actor.actor_id,
                plan.envelope.request.profile_id,
                plan.envelope.request.harness,
                &req.credential_id,
                &req.recipient,
            )
            .await?;
    }
    Ok(())
}

async fn load_owner_auth_epoch(
    server: &Gatehouse,
    actor_id: gatehouse_wire::ActorId,
) -> Result<Option<u64>, ServerError> {
    Ok(server
        .store
        .get("users", &actor_id.to_string())
        .await?
        .and_then(|doc| {
            doc.value
                .get("auth_epoch")
                .and_then(serde_json::Value::as_u64)
        }))
}

#[allow(clippy::too_many_arguments)]
async fn mint_and_assemble_leases(
    server: &Gatehouse,
    actor: &Principal,
    session: &SessionRecord,
    revision: u64,
    has_workspace_binding: bool,
    all_credentials: Vec<gatehouse_vault::LeaseRequest>,
    mcp_servers: Vec<gatehouse_wire::ExternalMcpServer>,
    mcp_credentials: Vec<gatehouse_vault::LeaseRequest>,
) -> Result<
    (
        Vec<gatehouse_wire::CredentialLease>,
        Vec<gatehouse_wire::ExternalMcpLaunchDescriptor>,
    ),
    ServerError,
> {
    let result = async {
        let leases = session_leases(server, actor, all_credentials).await?;
        let mcp_leases = session_leases(server, actor, mcp_credentials).await?;
        let descriptors = assemble_external_mcp_descriptors(
            server,
            actor,
            session.start.request.session_id,
            mcp_servers,
            mcp_leases,
        )
        .await?;
        Ok::<_, ServerError>((leases, descriptors))
    }
    .await;
    if result.is_err() && has_workspace_binding {
        server.fail_prepared_session(session, revision).await?;
    }
    result
}
