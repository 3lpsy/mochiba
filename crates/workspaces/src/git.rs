use super::placement::StoredPlacement;
use crate::{
    WorkspaceBindings as _, artifacts::acquire::bind_git_artifact, worktrees::git_worktree,
};
use gatehouse_store::Change;
use gatehouse_wire::{HarnessEvent, WorkspaceBinding, WorkspaceGitSource};
use gatehouse_workspace::{AcquisitionRoute, Workspace, WorkspaceSource};
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord, service::change,
};
use std::future::Future;

pub trait WorkspaceGit {
    fn workspace_event_changes(
        &self,
        machine: &str,
        session: &SessionRecord,
        event: &HarnessEvent,
    ) -> impl Future<Output = Result<Vec<Change>, ServerError>> + Send;
}

impl WorkspaceGit for Gatehouse {
    async fn workspace_event_changes(
        &self,
        machine: &str,
        session: &SessionRecord,
        event: &HarnessEvent,
    ) -> Result<Vec<Change>, ServerError> {
        let binding = self.workspace_session_binding(session.id).await?;
        let source = binding.as_ref().and_then(|binding| binding.git.as_ref());
        let Some(source) = source else {
            return if matches!(event, HarnessEvent::WorkspacePrepared { .. }) {
                Err(ServerError::Forbidden)
            } else {
                Ok(vec![])
            };
        };
        let binding = binding.as_ref().ok_or(ServerError::Forbidden)?;
        let (doc, mut placement): (_, StoredPlacement) = self
            .document("workspace_placements", &binding.workspace_id)
            .await?;
        if placement.placement.id != binding.placement_id
            || placement.placement.generation != binding.generation
            || placement.placement.machine_id != machine
            || placement.placement.path != binding.path
        {
            return Err(ServerError::Forbidden);
        }
        let HarnessEvent::WorkspacePrepared { workspace } = event else {
            return if placement.placement.checked_out_commit.is_none() {
                Err(ServerError::Conflict)
            } else {
                Ok(vec![])
            };
        };
        if workspace.workspace_id != binding.workspace_id
            || workspace.placement_id != binding.placement_id
            || workspace.generation != binding.generation
            || source
                .expected_commit
                .as_ref()
                .is_some_and(|expected| !expected.eq_ignore_ascii_case(&workspace.commit))
            || source
                .artifact
                .as_ref()
                .is_some_and(|artifact| artifact.manifest.commit != workspace.commit)
            || placement
                .placement
                .checked_out_commit
                .as_ref()
                .is_some_and(|expected| !expected.eq_ignore_ascii_case(&workspace.commit))
            || (source.reference.len() == 40
                && source.reference.bytes().all(|b| b.is_ascii_hexdigit())
                && !source.reference.eq_ignore_ascii_case(&workspace.commit))
        {
            return Err(ServerError::Forbidden);
        }
        let mut changes =
            pin_workspace_git_commit(self, &binding.workspace_id, &workspace.commit).await?;
        if placement.is_ready
            && placement.placement.checked_out_commit.as_deref() == Some(&workspace.commit)
        {
            return Ok(changes);
        }
        placement.is_ready = true;
        placement.placement.checked_out_commit = Some(workspace.commit.clone());
        changes.push(change(
            "workspace_placements",
            &binding.workspace_id,
            Some(doc.revision),
            &placement,
        )?);
        Ok(changes)
    }
}
pub(super) async fn configure_workspace_git(
    server: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    profile: &Profile,
    revision: u64,
    binding: &mut WorkspaceBinding,
    placement: &StoredPlacement,
) -> Result<Vec<Change>, ServerError> {
    let WorkspaceSource::Git {
        repository,
        reference,
        acquisition,
        credential_id,
        ssh_known_hosts,
        ca_pem,
    } = &workspace.source
    else {
        return Ok(vec![]);
    };
    let mut changes = Vec::new();
    let pin = workspace_git_commit(server, &workspace.id).await?;
    // Non-local runtimes stage standalone checkouts rather than host worktrees.
    let worktree = if profile.execution.is_worker_identity() {
        git_worktree(
            server,
            &workspace.id,
            actor.actor_id,
            binding.profile_id,
            repository,
        )
        .await?
    } else {
        None
    };
    binding.git = Some(Box::new(WorkspaceGitSource {
        worktree,
        credential: None,
        repository: repository.clone(),
        reference: reference.clone(),
        expected_commit: placement.placement.checked_out_commit.clone().or(pin),
        ssh_known_hosts: ssh_known_hosts.clone(),
        ca_pem: ca_pem.clone(),
        artifact: None,
    }));
    if !placement.is_ready && *acquisition == AcquisitionRoute::Gatehouse {
        let (_, machine): (_, Machine) = server
            .document("machines", &placement.placement.machine_id)
            .await?;
        ensure_staged_workspace_machine(workspace, profile, &machine)?;
        let artifact = bind_git_artifact(
            server,
            actor,
            workspace,
            revision,
            binding,
            &placement.placement.machine_id,
        )
        .await?;
        changes.extend(
            pin_workspace_git_commit(server, &workspace.id, &artifact.manifest.commit).await?,
        );
        let source = binding.git.as_mut().ok_or(ServerError::Invalid)?;
        source.expected_commit = Some(artifact.manifest.commit.clone());
        source.artifact = Some(artifact);
    } else if !placement.is_ready {
        let (_, machine): (_, Machine) = server
            .document("machines", &placement.placement.machine_id)
            .await?;
        ensure_git_machine(workspace, profile, &machine)?;
        if let Some(id) = credential_id {
            binding.git.as_mut().ok_or(ServerError::Invalid)?.credential =
                Some(gatehouse_wire::WorkspaceGitCredential {
                    credential_id: id.clone(),
                    connection_id: machine.connection_id.ok_or(ServerError::Unavailable)?,
                    expires_at_unix_seconds: mochiba_state::service::now() + 300,
                });
        }
    }
    Ok(changes)
}

pub(crate) async fn workspace_git_commit(
    server: &Gatehouse,
    id: &str,
) -> Result<Option<String>, ServerError> {
    server
        .store
        .get("workspace_git_pins", id)
        .await?
        .map(|row| serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable))
        .transpose()
}

async fn pin_workspace_git_commit(
    server: &Gatehouse,
    id: &str,
    commit: &str,
) -> Result<Vec<Change>, ServerError> {
    if let Some(pin) = workspace_git_commit(server, id).await? {
        return if pin.eq_ignore_ascii_case(commit) {
            Ok(vec![])
        } else {
            Err(ServerError::Conflict)
        };
    }
    Ok(vec![change(
        "workspace_git_pins",
        id,
        None,
        &commit.to_ascii_lowercase(),
    )?])
}
pub(super) fn ensure_staged_workspace_machine(
    workspace: &Workspace,
    profile: &Profile,
    machine: &Machine,
) -> Result<(), ServerError> {
    if !profile.execution.is_worker_identity()
        && matches!(
            workspace.source,
            WorkspaceSource::Git { .. } | WorkspaceSource::Empty
        )
        && !machine.supports_staged_git_workspaces
    {
        return Err(ServerError::Unavailable);
    }
    Ok(())
}

pub(super) fn ensure_git_machine(
    workspace: &Workspace,
    profile: &Profile,
    machine: &Machine,
) -> Result<(), ServerError> {
    ensure_staged_workspace_machine(workspace, profile, machine)?;
    let WorkspaceSource::Git {
        repository,
        acquisition: AcquisitionRoute::Orchestrator,
        credential_id,
        ssh_known_hosts,
        ..
    } = &workspace.source
    else {
        return Ok(());
    };
    if credential_id.is_some() && !machine.is_workspace_git_credentials_available {
        return Err(ServerError::Unavailable);
    }
    let origin = gatehouse_wire::workspace_git_origin(repository, false)
        .map_err(|_| ServerError::Invalid)?;
    if !machine.workspace_git_origins.iter().any(|entry| {
        gatehouse_wire::workspace_git_origin(entry, true).is_ok_and(|allowed| allowed == origin)
    }) {
        return Err(ServerError::Unavailable);
    }
    if origin.starts_with("ssh://")
        && ssh_known_hosts.is_none()
        && !machine.is_workspace_git_ssh_known_hosts_available
    {
        return Err(ServerError::Unavailable);
    }
    Ok(())
}
