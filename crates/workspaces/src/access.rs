use gatehouse_workspace::{PlacementPolicy, Workspace, WorkspaceSource};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError};

pub(super) async fn is_workspace_visible(
    server: &Gatehouse,
    actor: &Principal,
    value: &Workspace,
) -> Result<bool, ServerError> {
    if actor.is_admin || actor.actor_id == value.owner_id {
        return Ok(true);
    }
    is_workspace_user(server, actor, value).await
}

pub(crate) async fn is_workspace_user(
    server: &Gatehouse,
    actor: &Principal,
    value: &Workspace,
) -> Result<bool, ServerError> {
    if actor.actor_id == value.owner_id || value.access.users.contains(&actor.actor_id) {
        return Ok(true);
    }
    if value.access.teams.is_empty() {
        return Ok(false);
    }
    for team in server.vault()?.teams(access(actor)).await? {
        if team.team.is_active
            && team.team.members.contains(&actor.actor_id)
            && value.access.teams.contains(&team.team.id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn ensure_workspace_references(
    server: &Gatehouse,
    actor: &Principal,
    value: &Workspace,
) -> Result<(), ServerError> {
    server
        .document::<mochiba_accounts::User>("users", &value.owner_id.to_string())
        .await?;
    for user in &value.access.users {
        server
            .document::<mochiba_accounts::User>("users", &user.to_string())
            .await?;
    }
    // Access lists may name a team or profile created later; one that exists must be usable.
    for team in &value.access.teams {
        match server.vault()?.team(access(actor), team).await {
            Ok(record) if !record.team.is_active => return Err(ServerError::Forbidden),
            Ok(_) | Err(gatehouse_vault::VaultError::Missing) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut profiles = Vec::new();
    for id in &value.allowed_profiles {
        if !actor.is_profile_allowed(*id) {
            return Err(ServerError::Forbidden);
        }
        let Some(document) = server.store.get("profiles", &id.to_string()).await? else {
            continue;
        };
        let profile: Profile =
            serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
        if !actor.is_target_allowed(&profile.execution) {
            return Err(ServerError::Forbidden);
        }
        profiles.push(profile);
    }
    let machines = match &value.placement {
        PlacementPolicy::Orchestrator { machine_id } => vec![machine_id],
        PlacementPolicy::Eligible { machine_ids } => machine_ids.iter().collect(),
        // Shared storage registration is separate; definitions may be saved before attachment.
        PlacementPolicy::SharedStorage { .. } => Vec::new(),
    };
    for id in machines {
        let (_, machine): (_, mochiba_state::Machine) = server.document("machines", id).await?;
        server
            .ensure_worker_access(machine.deployment_id.as_deref(), Some(actor))
            .await?;
        if machine.is_revoked || !value.allowed_profiles.contains(&machine.profile_id) {
            return Err(ServerError::Forbidden);
        }
        if let WorkspaceSource::LocalDirectory { path, .. } = &value.source {
            let profile = profiles
                .iter()
                .find(|p| p.id == machine.profile_id)
                .ok_or(ServerError::Forbidden)?;
            if !profile
                .workspace_roots
                .iter()
                .any(|root| std::path::Path::new(path).starts_with(root))
            {
                return Err(ServerError::Forbidden);
            }
        }
    }
    if let WorkspaceSource::Git {
        repository,
        credential_id: Some(id),
        acquisition,
        ..
    } = &value.source
    {
        let recipient = value
            .git_credential_recipient()
            .map_err(|_| ServerError::Invalid)?
            .ok_or(ServerError::Invalid)?;
        let credential = server.vault()?.get_usable(access(actor), id).await?;
        let host_recipients = url::Url::parse(repository)
            .ok()
            .filter(|u| u.scheme() == "https")
            .and_then(|u| u.host_str().map(str::to_owned))
            .and_then(|h| gatehouse_wire::forge_host_recipients(&h).ok())
            .unwrap_or_default();
        let is_legacy_git = credential.metadata.allowed_deliveries.iter().any(|d| {
            d.purpose == gatehouse_wire::CredentialPurpose::AssetFetch && d.recipient == recipient
        });
        let is_git_hosting = *acquisition == gatehouse_workspace::AcquisitionRoute::Gatehouse
            && repository.starts_with("https://")
            && credential.metadata.git.is_none()
            && credential.metadata.allowed_deliveries.iter().any(|d| {
                d.purpose == gatehouse_wire::CredentialPurpose::GitHosting
                    && (d.recipient == recipient || host_recipients.contains(&d.recipient))
            });
        if credential.metadata.ai.is_some()
            || !credential.metadata.is_active
            || !value
                .allowed_profiles
                .iter()
                .all(|id| credential.metadata.allowed_profiles.contains(id))
            || !(is_legacy_git || is_git_hosting)
        {
            return Err(ServerError::Forbidden);
        }
    }
    Ok(())
}

pub(super) fn ensure_manage(actor: &Principal, workspace: &Workspace) -> Result<(), ServerError> {
    if actor.is_admin || actor.actor_id == workspace.owner_id {
        Ok(())
    } else {
        Err(ServerError::Forbidden)
    }
}
fn access(actor: &Principal) -> gatehouse_vault::Access {
    gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    }
}
