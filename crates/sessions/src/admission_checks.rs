use gatehouse_wire::StartSessionEnvelope;
use mochiba_networking::NetworkValidation as _;
use mochiba_providers::ProviderLaunch as _;
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord, service::now,
};
use mochiba_workspaces::{WorkspaceAdmissionService as _, WorkspaceBindings as _, WorkspaceStart};

use crate::policy::{ensure_profile_policy, ensure_profile_with_binding};

pub(super) fn ensure_machine(
    machine: &Machine,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
) -> Result<(), ServerError> {
    if !envelope
        .request
        .options
        .runtime
        .required
        .is_subset(&machine.capabilities)
        || machine.is_revoked
        || machine.is_draining
        || machine.last_heartbeat + 60 < now()
        || machine.expires_at <= now()
        || machine.profile_id != profile.id
    {
        return Err(ServerError::Unavailable);
    }
    if envelope.request.harness == gatehouse_wire::HarnessKind::Acp {
        let Some(agent_id) = envelope.request.options.acp_agent_id.as_deref() else {
            return Err(ServerError::Invalid);
        };
        if !machine.acp_agents.iter().any(|agent| agent.id == agent_id) {
            return Err(ServerError::Unavailable);
        }
    }
    Ok(())
}

pub(super) fn ensure_credential_requests(
    requests: &[gatehouse_vault::LeaseRequest],
    session_id: gatehouse_wire::SessionId,
) -> Result<(), ServerError> {
    if requests.len() > 32
        || requests
            .iter()
            .any(|request| request.session_id != session_id)
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

pub(super) fn ensure_retry(
    session: &SessionRecord,
    envelope: &StartSessionEnvelope,
    machine_id: &str,
    credentials: &[gatehouse_vault::LeaseRequest],
) -> Result<(), ServerError> {
    let mut original = session.start.clone();
    if session.inline_catalog_asset_count > 0 {
        if original.request.assets.len() < session.inline_catalog_asset_count {
            return Err(ServerError::Conflict);
        }
        let keep = original.request.assets.len() - session.inline_catalog_asset_count;
        original.request.assets.truncate(keep);
    } else {
        original
            .request
            .assets
            .retain(|asset| asset.placement != gatehouse_wire::AssetPlacement::Harness);
    }
    if original != *envelope
        || session.machine_id != machine_id
        || serde_json::to_value(&session.credential_requests).ok()
            != serde_json::to_value(credentials).ok()
    {
        return Err(ServerError::Conflict);
    }
    Ok(())
}

pub(super) fn merge_credentials(
    explicit: &[gatehouse_vault::LeaseRequest],
    profile: &[gatehouse_vault::LeaseRequest],
    session_id: gatehouse_wire::SessionId,
) -> Result<Vec<gatehouse_vault::LeaseRequest>, ServerError> {
    let all = explicit.iter().chain(profile).cloned().collect::<Vec<_>>();
    ensure_credential_requests(&all, session_id)?;
    let mut names = std::collections::BTreeSet::new();
    if all
        .iter()
        .any(|request| !names.insert(&request.environment_name))
    {
        return Err(ServerError::Invalid);
    }
    Ok(all)
}

pub(super) fn ensure_start_actor(
    actor: &Principal,
    envelope: &StartSessionEnvelope,
    credentials: &[gatehouse_vault::LeaseRequest],
) -> Result<(), ServerError> {
    use gatehouse_wire::EnsureValid;
    ensure_credential_requests(credentials, envelope.request.session_id)?;
    envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
    if actor.actor_id != envelope.actor_id
        || !actor.is_profile_allowed(envelope.request.profile_id)
        || !actor.is_target_allowed(&envelope.request.execution)
    {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

/// Read-only authorization pre-flight run before unlocked `on_attach` remote fetches.
pub(super) async fn preflight_on_attach(
    server: &Gatehouse,
    actor: &Principal,
    envelope: &StartSessionEnvelope,
    provider: Option<&mochiba_providers::SessionProvider>,
    workspace: Option<&WorkspaceStart>,
) -> Result<Option<Profile>, ServerError> {
    let binding_id = envelope.request.session_id.to_string();
    server.ensure_session_binding(&binding_id, provider).await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &envelope.request.profile_id.to_string())
        .await?;
    ensure_profile_policy(&profile, envelope)?;
    server.ensure_profile_network(&profile).await?;
    if let Some(spec) = workspace {
        server
            .ensure_workspace_use(actor, &spec.id, &profile)
            .await?;
    } else {
        let prior = server
            .workspace_session_binding(envelope.request.session_id)
            .await?;
        let inherited = match server
            .continuation_parent(envelope.request.session_id)
            .await?
        {
            Some(parent) => server.workspace_session_binding(parent).await?,
            None => None,
        };
        if let Some(binding) = prior.or(inherited) {
            server
                .ensure_workspace_use(actor, &binding.workspace_id, &profile)
                .await?;
        } else {
            ensure_profile_with_binding(&profile, envelope, None)?;
        }
    }
    if server.store.get("sessions", &binding_id).await?.is_some() {
        return Ok(None);
    }
    Ok(Some(profile))
}
