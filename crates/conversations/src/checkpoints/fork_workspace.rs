use gatehouse_conversation::ForkCheckpoint;
use mochiba_sessions::SessionWorkspace as _;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord};
use mochiba_workspaces::{WorkspaceBindings as _, WorkspaceService as _};

pub(super) async fn child_workspace(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    source: &SessionRecord,
    request: &ForkCheckpoint,
    workflow_name: Option<&str>,
) -> Result<mochiba_workspaces::WorkspaceStart, ServerError> {
    use gatehouse_workspace::{Durability, PlacementPolicy, Workspace, WorkspaceSource};
    if let Some(selected) = &request.workspace_id {
        let selected = server.workspace(actor, selected).await?;
        if selected.value.owner_id != actor.actor_id
            || server
                .workspace_session_binding(source.id)
                .await?
                .is_some_and(|b| b.workspace_id == selected.value.id)
            || matches!(
                selected.value.source,
                WorkspaceSource::LocalDirectory { .. }
            )
        {
            return Err(ServerError::Forbidden);
        }
        return Ok(mochiba_workspaces::WorkspaceStart {
            id: selected.value.id,
            revision: selected.revision,
        });
    }
    let kind = if workflow_name.is_some() {
        "workflow"
    } else {
        "fork"
    };
    let id = format!("{kind}-{}", request.destination);
    let workspace = Workspace {
        id: id.clone(),
        label: workflow_name.map_or_else(|| format!("Fork of {}", source.id), str::to_owned),
        owner_id: actor.actor_id,
        enabled: true,
        allowed_profiles: [profile.id].into(),
        access: gatehouse_workspace::WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Scratch,
        placement: PlacementPolicy::Orchestrator {
            machine_id: request.machine_id.clone(),
        },
        transfer: if let Some(original) = server
            .session_workspace(actor, &source.id.to_string())
            .await?
        {
            original.value.transfer
        } else {
            gatehouse_workspace::TransferPolicy::default()
        },
    };
    match server.put_workspace(actor, None, workspace.clone()).await {
        Ok(()) | Err(ServerError::Conflict) => {}
        Err(error) => return Err(error),
    }
    let current = server.workspace(actor, &id).await?;
    if current.value != workspace {
        return Err(ServerError::Conflict);
    }
    Ok(mochiba_workspaces::WorkspaceStart {
        id,
        revision: current.revision,
    })
}
