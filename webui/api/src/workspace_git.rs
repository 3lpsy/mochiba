use crate::{ApiError, Client, Machine};
use gatehouse_wire::ProfileId;
use gatehouse_workspace::{AcquisitionRoute, PlacementPolicy, Workspace, WorkspaceSource};

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct WorkspaceGitSupport {
    pub gatehouse: bool,
    #[serde(default)]
    pub can_use: bool,
    #[serde(default)]
    pub git_credential_profiles: Option<Vec<ProfileId>>,
    pub has_ready_placement: bool,
    #[serde(default)]
    pub placement_machine_id: Option<String>,
    #[serde(default)]
    pub placement_storage_id: Option<String>,
}
impl Client {
    pub async fn workspace_git_support(&self, id: &str) -> Result<WorkspaceGitSupport, ApiError> {
        self.get(&format!(
            "/api/v1/workspaces/{}/support",
            crate::request::segment(id)?
        ))
        .await
    }
}

/// A capability hint only. The server rechecks current permissions and placement at launch.
pub fn git_workspace_unavailable(
    workspace: &Workspace,
    profile: Option<ProfileId>,
    machines: &[Machine],
    managed_profiles: &std::collections::BTreeSet<ProfileId>,
    support: Option<&Result<WorkspaceGitSupport, ApiError>>,
) -> Option<&'static str> {
    let WorkspaceSource::Git {
        repository,
        credential_id,
        acquisition,
        ssh_known_hosts,
        ..
    } = &workspace.source
    else {
        return None;
    };
    if !workspace
        .allowed_profiles
        .iter()
        .any(|id| managed_profiles.contains(id) && profile.is_none_or(|selected| selected == *id))
    {
        return Some("Git workspaces require a supported profile target");
    }
    let support = match support {
        Some(Ok(support)) => support,
        Some(Err(_)) => return Some("Git support check failed. Refresh setup"),
        None => return Some("Checking Git support"),
    };
    if let Some(reason) =
        workspace_placement_unavailable(profile, machines, Some(&Ok(support.clone())))
    {
        return Some(reason);
    }
    if support.has_ready_placement {
        return support
            .placement_machine_id
            .is_none()
            .then_some("Checkout placement is unknown. Refresh setup");
    }
    if credential_id.is_some()
        && !support
            .git_credential_profiles
            .as_ref()
            .is_some_and(|profiles| {
                profiles.iter().any(|id| {
                    workspace.allowed_profiles.contains(id)
                        && managed_profiles.contains(id)
                        && profile.is_none_or(|selected| selected == *id)
                })
            })
    {
        return Some("Git secret use is unavailable for this profile");
    }
    let Ok(origin) = gatehouse_wire::workspace_git_origin(repository, false) else {
        return Some("Use a valid HTTPS or SSH repository URL");
    };
    if *acquisition == AcquisitionRoute::Gatehouse {
        if !support.gatehouse {
            return Some(if origin.starts_with("ssh://") {
                "Gatehouse has not enabled this SSH origin or pinned SSH known_hosts"
            } else {
                "Gatehouse has not enabled this repository origin"
            });
        }
        return (!is_staged_git_machine_available(workspace, profile, machines, managed_profiles))
            .then_some("No eligible orchestrator advertises staged Git workspace support");
    }

    let is_ssh = origin.starts_with("ssh://");
    let is_supported = is_orchestrator_git_supported(
        workspace,
        profile,
        machines,
        managed_profiles,
        &origin,
        is_ssh,
        ssh_known_hosts.is_some(),
        credential_id.is_some(),
    );
    (!is_supported).then_some(if credential_id.is_some() {
        "No eligible orchestrator can acquire this private repository. Check service credentials or choose Gatehouse"
    } else if is_ssh {
        "No eligible orchestrator trusts this SSH origin with pinned known_hosts"
    } else {
        "No eligible orchestrator trusts this repository origin"
    })
}

#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn is_orchestrator_git_supported(
    workspace: &Workspace,
    profile: Option<ProfileId>,
    machines: &[Machine],
    managed_profiles: &std::collections::BTreeSet<ProfileId>,
    origin: &str,
    is_ssh: bool,
    has_workspace_known_hosts: bool,
    needs_credential: bool,
) -> bool {
    machines.iter().any(|machine| {
        !machine.is_revoked
            && !machine.is_draining
            && profile.is_none_or(|profile| profile == machine.profile_id)
            && workspace.allowed_profiles.contains(&machine.profile_id)
            && managed_profiles.contains(&machine.profile_id)
            && match &workspace.placement {
                PlacementPolicy::Orchestrator { machine_id } => machine.id == *machine_id,
                PlacementPolicy::Eligible { machine_ids } => {
                    machine_ids.is_empty() || machine_ids.contains(&machine.id)
                }
                PlacementPolicy::SharedStorage { storage_id } => {
                    machine.shared_storage_ids.contains(storage_id)
                }
            }
            && is_machine_staged_git_capable(machine)
            && machine.workspace_git_origins.iter().any(|value| {
                gatehouse_wire::workspace_git_origin(value, true)
                    .is_ok_and(|candidate| candidate == origin)
            })
            && (!is_ssh
                || has_workspace_known_hosts
                || machine.is_workspace_git_ssh_known_hosts_available)
            && (!needs_credential || machine.is_workspace_git_credentials_available)
    })
}
#[cfg(test)]
mod tests;

pub fn managed_workspace_profiles<'a>(
    profiles: impl Iterator<Item = &'a crate::Profile>,
) -> std::collections::BTreeSet<ProfileId> {
    profiles
        .filter(|profile| profile.enabled && profile.execution.is_staged_git_workspace_supported())
        .map(|profile| profile.id)
        .collect()
}

fn is_machine_staged_git_capable(machine: &Machine) -> bool {
    match machine.runtime_backend {
        Some(
            gatehouse_wire::RuntimeBackend::Docker
            | gatehouse_wire::RuntimeBackend::Podman
            | gatehouse_wire::RuntimeBackend::Kubernetes
            | gatehouse_wire::RuntimeBackend::Libvirt
            | gatehouse_wire::RuntimeBackend::Firecracker
            | gatehouse_wire::RuntimeBackend::Bwrap,
        ) => machine.supports_staged_git_workspaces,
        _ => true,
    }
}

fn is_staged_git_machine_available(
    workspace: &Workspace,
    profile: Option<ProfileId>,
    machines: &[Machine],
    managed_profiles: &std::collections::BTreeSet<ProfileId>,
) -> bool {
    let mut has_matching = false;
    for machine in machines {
        if machine.is_revoked
            || machine.is_draining
            || profile.is_some_and(|selected| selected != machine.profile_id)
            || !workspace.allowed_profiles.contains(&machine.profile_id)
            || !managed_profiles.contains(&machine.profile_id)
        {
            continue;
        }
        let matches_placement = match &workspace.placement {
            PlacementPolicy::Orchestrator { machine_id } => machine.id == *machine_id,
            PlacementPolicy::Eligible { machine_ids } => {
                machine_ids.is_empty() || machine_ids.contains(&machine.id)
            }
            PlacementPolicy::SharedStorage { storage_id } => {
                machine.shared_storage_ids.contains(storage_id)
            }
        };
        if !matches_placement {
            continue;
        }
        has_matching = true;
        if is_machine_staged_git_capable(machine) {
            return true;
        }
    }
    !has_matching
}

pub fn workspace_placement_unavailable(
    profile: Option<ProfileId>,
    machines: &[Machine],
    support: Option<&Result<WorkspaceGitSupport, ApiError>>,
) -> Option<&'static str> {
    let support = match support {
        Some(Ok(support)) => support,
        Some(Err(_)) => return Some("Workspace support check failed. Refresh setup"),
        None => return Some("Checking workspace support"),
    };
    if !support.can_use {
        return Some("Workspace use has not been granted to your account");
    }
    if let Some(storage_id) = support.placement_storage_id.as_ref() {
        return (!machines.iter().any(|machine| {
            !machine.is_revoked
                && !machine.is_draining
                && profile.is_none_or(|profile| machine.profile_id == profile)
                && machine.shared_storage_ids.contains(storage_id)
        }))
        .then_some("Shared storage is not mounted on an available orchestrator");
    }
    let machine_id = support.placement_machine_id.as_ref()?;
    (!machines.iter().any(|machine| {
        machine.id == *machine_id
            && !machine.is_revoked
            && !machine.is_draining
            && profile.is_none_or(|profile| machine.profile_id == profile)
    }))
    .then_some("Workspace is pinned to an orchestrator unavailable to this profile")
}
