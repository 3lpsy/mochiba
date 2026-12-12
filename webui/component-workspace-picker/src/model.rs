use gatehouse_webui_api::{
    Versioned,
    workspace::{PlacementPolicy, Workspace},
};
use gatehouse_wire::ProfileId;

pub const SCRATCH: &str = "__new_scratch__";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchWorkspace {
    ProfileFolder,
    Scratch,
    Saved { id: String, revision: u64 },
}

pub fn unavailable(
    workspace: &Workspace,
    profile: Option<ProfileId>,
    machines: &[gatehouse_webui_api::Machine],
) -> Option<&'static str> {
    if !workspace.enabled {
        Some("Disabled")
    } else if profile.is_none_or(|id| !workspace.allowed_profiles.contains(&id)) {
        Some("Not available to this profile")
    } else if let PlacementPolicy::SharedStorage { storage_id } = &workspace.placement {
        let mounted = machines.iter().any(|machine| {
            !machine.is_revoked
                && !machine.is_draining
                && profile.is_none_or(|id| machine.profile_id == id)
                && workspace.allowed_profiles.contains(&machine.profile_id)
                && machine.shared_storage_ids.contains(storage_id)
        });
        (!mounted).then_some("Shared storage is not mounted on an available orchestrator")
    } else {
        None
    }
}

pub fn resolve(
    selected: &str,
    profile: ProfileId,
    rows: &[Versioned<Workspace>],
    machines: &[gatehouse_webui_api::Machine],
) -> Result<LaunchWorkspace, String> {
    match selected {
        "" => Ok(LaunchWorkspace::ProfileFolder),
        SCRATCH => Ok(LaunchWorkspace::Scratch),
        id => {
            let row = rows.iter().find(|row| row.value.id == id)
                .ok_or("This workspace is unavailable. Your selection is kept; choose another workspace or refresh.")?;
            if let Some(reason) = unavailable(&row.value, Some(profile), machines) {
                return Err(format!("{}: {reason}.", row.value.label));
            }
            Ok(LaunchWorkspace::Saved {
                id: id.into(),
                revision: row.revision,
            })
        }
    }
}

pub fn runtime_unavailable(
    profile: Option<ProfileId>,
    managed: &std::collections::BTreeSet<ProfileId>,
) -> Option<&'static str> {
    profile
        .is_none_or(|id| !managed.contains(&id))
        .then_some("Managed workspaces require a supported runtime target")
}

pub fn local_directory_unavailable(
    workspace: &Workspace,
    is_worker_identity: bool,
) -> Option<&'static str> {
    (matches!(
        workspace.source,
        gatehouse_webui_api::workspace::WorkspaceSource::LocalDirectory { .. }
    ) && !is_worker_identity)
        .then_some("Local directory workspaces require a local process or Firemage guest")
}
