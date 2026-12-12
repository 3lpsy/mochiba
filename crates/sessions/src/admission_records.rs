use super::admission_checks::ensure_machine;
use gatehouse_wire::{
    AgentToolsLaunchGrant, CredentialLease, ExternalMcpLaunchDescriptor, ExternalMcpServer,
    RemoteAssetDescriptor, SessionNetworkConfig, StartSessionEnvelope, WorkspaceBinding,
};
use mochiba_networking::NetworkValidation as _;
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{Gatehouse, Machine, Profile, ServerError, SessionRecord, service::change};

pub(super) async fn dispatch_prepared_session(
    server: &Gatehouse,
    session: &SessionRecord,
    session_revision: u64,
    machine: &Machine,
    machine_revision: u64,
    message: &orch_control::ServerMessage,
    extra_changes: Vec<gatehouse_store::Change>,
) -> Result<(), ServerError> {
    let mut changes = vec![
        change("machines", &machine.id, Some(machine_revision), machine)?,
        change(
            "assignments",
            &format!("{}-{:020}", machine.id, machine.next_assignment),
            None,
            message,
        )?,
        change(
            "sessions",
            &session.id.to_string(),
            Some(session_revision),
            session,
        )?,
    ];
    changes.extend(extra_changes);
    server.store.apply(changes).await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn preparing_record(
    envelope: &StartSessionEnvelope,
    machine: &str,
    credentials: Vec<gatehouse_vault::LeaseRequest>,
    profile_credentials: Vec<gatehouse_vault::LeaseRequest>,
    remote_assets: Vec<RemoteAssetDescriptor>,
    remote_asset_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    external_mcp_servers: Vec<ExternalMcpServer>,
    external_mcp_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    inline_catalog_asset_count: usize,
    owner_auth_epoch: Option<u64>,
    egress_placement: gatehouse_wire::EgressPlacement,
    egress_credential_ids: Vec<String>,
) -> SessionRecord {
    SessionRecord {
        id: envelope.request.session_id,
        owner_id: envelope.actor_id,
        machine_id: machine.into(),
        start: envelope.clone(),
        status: "preparing".into(),
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        failure_reason: None,
        credential_requests: credentials,
        profile_credential_requests: profile_credentials,
        remote_assets,
        remote_asset_credential_requests,
        external_mcp_servers,
        external_mcp_credential_requests,
        inline_catalog_asset_count,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: std::collections::BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch,
        egress_placement,
        egress_credential_ids,
    }
}

pub(super) async fn prepare_session_record(
    server: &Gatehouse,
    session: &SessionRecord,
    existing: Option<u64>,
    provider: Option<&mochiba_providers::SessionProvider>,
    mut workspace_changes: Vec<gatehouse_store::Change>,
) -> Result<u64, ServerError> {
    if let Some(revision) = existing {
        if !workspace_changes.is_empty() {
            server.store.apply(workspace_changes).await?;
        }
        return Ok(revision);
    }
    let id = session.id.to_string();
    let mut changes = vec![change("sessions", &id, None, session)?];
    changes.append(&mut workspace_changes);
    if let Some(binding) = provider {
        changes.push(change("session_providers", &id, None, binding)?);
    }
    server.store.apply(changes).await?;
    Ok(server
        .store
        .get("sessions", &id)
        .await?
        .ok_or(ServerError::Unavailable)?
        .revision)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_assignment(
    server: &Gatehouse,
    machine: &Machine,
    envelope: StartSessionEnvelope,
    credentials: Vec<CredentialLease>,
    remote_assets: Vec<RemoteAssetDescriptor>,
    workspace: Option<WorkspaceBinding>,
    network: Option<SessionNetworkConfig>,
    agent_tools: Option<AgentToolsLaunchGrant>,
    external_mcp_servers: Vec<ExternalMcpLaunchDescriptor>,
) -> Result<orch_control::ServerMessage, ServerError> {
    let expires_at_unix_seconds = mochiba_state::now() + 300;
    let workspace_from = server
        .continuation_parent(envelope.request.session_id)
        .await?;
    Ok(orch_control::ServerMessage::Start {
        traceparent: gatehouse_trace_context::traceparent(),
        sequence: machine.next_assignment,
        expires_at_unix_seconds,
        envelope: Box::new(envelope),
        workspace_from,
        credentials,
        remote_assets,
        workspace,
        network: network.map(Box::new),
        agent_tools,
        external_mcp_servers,
    })
}

pub(super) async fn prepare_assignment_machine(
    server: &Gatehouse,
    machine_id: &str,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
) -> Result<(u64, Machine, Option<SessionNetworkConfig>), ServerError> {
    let (doc, mut machine): (_, Machine) = server.document("machines", machine_id).await?;
    ensure_machine(&machine, profile, envelope)?;
    let network = server
        .resolve_session_network_for_machine(
            profile,
            &machine,
            envelope.request.owner_id,
            envelope.request.session_id,
        )
        .await?;
    ensure_capacity(server, &machine, profile, envelope.request.session_id).await?;
    machine.next_assignment = machine
        .next_assignment
        .checked_add(1)
        .ok_or(ServerError::Conflict)?;
    Ok((doc.revision, machine, network))
}

async fn ensure_capacity(
    server: &Gatehouse,
    machine: &Machine,
    profile: &Profile,
    session_id: gatehouse_wire::SessionId,
) -> Result<(), ServerError> {
    let sessions = server.store.list("sessions", 1000).await?;
    let active = sessions
        .iter()
        .filter(|document| {
            document.id != session_id.to_string()
                && document.value["machine_id"] == machine.id
                && !matches!(
                    document.value["status"].as_str(),
                    Some("completed" | "failed" | "stopped")
                )
        })
        .count();
    if active >= machine.capacity.min(profile.max_sessions) as usize {
        return Err(ServerError::Conflict);
    }
    Ok(())
}
