use gatehouse_wire::{RuntimeCapability, StartSessionEnvelope};
use gatehouse_workspace::{PlacementPolicy, Workspace};
use mochiba_networking::NetworkValidation as _;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError};
use mochiba_workers::WorkerAdmission as _;
use std::collections::BTreeSet;

pub(super) fn shared_storage_path(
    machine: &Machine,
    storage_id: &str,
    workspace_id: &str,
) -> Result<String, ServerError> {
    let root = machine
        .shared_storage_roots
        .get(storage_id)
        .ok_or(ServerError::Unavailable)?;
    std::path::Path::new(root)
        .join(".gatehouse-workspaces")
        .join(workspace_id)
        .to_str()
        .ok_or(ServerError::Invalid)
        .map(str::to_owned)
}

pub(super) async fn choose_workspace_machine(
    server: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    target: Option<&str>,
) -> Result<Machine, ServerError> {
    if let PlacementPolicy::SharedStorage { storage_id } = &workspace.placement {
        return choose_shared_storage_machine(
            server, actor, workspace, profile, envelope, storage_id, target, None, true,
        )
        .await;
    }
    let preferred = match (&workspace.placement, target) {
        (PlacementPolicy::Orchestrator { machine_id }, Some(id)) if machine_id != id => {
            return Err(ServerError::Conflict);
        }
        (PlacementPolicy::Orchestrator { machine_id }, _) => Some(machine_id.as_str()),
        (PlacementPolicy::Eligible { machine_ids }, Some(id))
            if !machine_ids.is_empty() && !machine_ids.contains(id) =>
        {
            return Err(ServerError::Conflict);
        }
        (PlacementPolicy::Eligible { .. }, target) => target,
        (PlacementPolicy::SharedStorage { .. }, _) => return Err(ServerError::Unavailable),
    };
    let network_caps = server
        .profile_required_network_capabilities(profile)
        .await?;
    if let Some(machine_id) = preferred {
        let (_, machine): (_, Machine) = server.document("machines", machine_id).await?;
        super::admission_checks::ensure_placement_machine(
            &machine,
            profile,
            envelope,
            &network_caps,
        )?;
        server
            .ensure_profile_network_machine(profile, &machine)
            .await?;
        super::git::ensure_git_machine(workspace, profile, &machine)?;
        return Ok(machine);
    }
    let PlacementPolicy::Eligible { machine_ids } = &workspace.placement else {
        return Err(ServerError::Unavailable);
    };
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("machines", after.as_deref(), 100)
            .await?;
        for row in page.documents {
            let machine: Machine =
                serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
            if server
                .ensure_worker_assignment(&machine, actor, envelope.request.session_id)
                .await
                .is_ok()
                && (machine_ids.is_empty() || machine_ids.contains(&machine.id))
                && super::git::ensure_git_machine(workspace, profile, &machine).is_ok()
                && super::admission_checks::ensure_placement_machine(
                    &machine,
                    profile,
                    envelope,
                    &network_caps,
                )
                .is_ok()
                && server
                    .ensure_profile_network_machine(profile, &machine)
                    .await
                    .is_ok()
            {
                return Ok(machine);
            }
        }
        after = page.next;
        if after.is_none() {
            return Err(ServerError::Unavailable);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn choose_shared_storage_machine(
    server: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    storage_id: &str,
    target: Option<&str>,
    preferred: Option<&str>,
    needs_git_acquire: bool,
) -> Result<Machine, ServerError> {
    let network_caps = server
        .profile_required_network_capabilities(profile)
        .await?;
    if let Some(machine_id) = target {
        let (_, machine): (_, Machine) = server.document("machines", machine_id).await?;
        ensure_shared_candidate(
            server,
            actor,
            workspace,
            profile,
            envelope,
            &machine,
            storage_id,
            needs_git_acquire,
            &network_caps,
        )
        .await?;
        return Ok(machine);
    }
    if let Some(machine_id) = preferred
        && let Ok((_, machine)) = server.document::<Machine>("machines", machine_id).await
        && ensure_shared_candidate(
            server,
            actor,
            workspace,
            profile,
            envelope,
            &machine,
            storage_id,
            needs_git_acquire,
            &network_caps,
        )
        .await
        .is_ok()
    {
        return Ok(machine);
    }
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("machines", after.as_deref(), 100)
            .await?;
        for row in page.documents {
            let machine: Machine =
                serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
            if ensure_shared_candidate(
                server,
                actor,
                workspace,
                profile,
                envelope,
                &machine,
                storage_id,
                needs_git_acquire,
                &network_caps,
            )
            .await
            .is_ok()
            {
                return Ok(machine);
            }
        }
        after = page.next;
        if after.is_none() {
            return Err(ServerError::Unavailable);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn ensure_shared_candidate(
    server: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    machine: &Machine,
    storage_id: &str,
    needs_git_acquire: bool,
    network_caps: &BTreeSet<RuntimeCapability>,
) -> Result<(), ServerError> {
    if !machine.shared_storage_roots.contains_key(storage_id) {
        return Err(ServerError::Unavailable);
    }
    server
        .ensure_worker_assignment(machine, actor, envelope.request.session_id)
        .await?;
    super::admission_checks::ensure_placement_machine(machine, profile, envelope, network_caps)?;
    if needs_git_acquire {
        super::git::ensure_git_machine(workspace, profile, machine)?;
    } else {
        super::git::ensure_staged_workspace_machine(workspace, profile, machine)?;
    }
    Ok(())
}
