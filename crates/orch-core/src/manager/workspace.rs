use super::SessionManager;
#[cfg(target_os = "linux")]
use super::workspace_identity::PlacementIdentity;
#[cfg(target_os = "linux")]
use super::workspace_support::chown_tree_no_follow;
pub(super) use super::workspace_support::ensure_workspace_binding;
use crate::CoreError;
use gatehouse_wire::{ExecutionTarget, StartSessionEnvelope, WorkspaceBinding, WorkspacePrepared};
use orch_runtime::{BackendKind, RuntimeIdentity, StagedWorkspaceInput};
use std::path::Path;
impl SessionManager {
    pub(super) async fn prepare_workspace(
        &self,
        envelope: &StartSessionEnvelope,
        binding: Option<&WorkspaceBinding>,
        artifacts: Option<&dyn orch_workspace_git::WorkspaceArtifactSource>,
        credentials: Option<&dyn orch_workspace_git::WorkspaceCredentialSource>,
    ) -> Result<(Option<WorkspacePrepared>, Option<StagedWorkspaceInput>), CoreError> {
        let Some(binding) = binding else {
            return Ok((None, None));
        };
        gatehouse_wire::EnsureValid::ensure_valid(binding)?;
        let execution_allowed = if binding.is_managed {
            envelope
                .request
                .execution
                .is_staged_git_workspace_supported()
        } else {
            envelope.request.execution.is_worker_identity()
        };
        if binding.actor_id != envelope.actor_id
            || binding.session_id != envelope.request.session_id
            || binding.profile_id != envelope.request.profile_id
            || binding.path != envelope.request.workspace
            || !envelope.request.options.additional_directories.is_empty()
            || !execution_allowed
        {
            return Err(CoreError::Unauthorized(
                "workspace assignment mismatch or unsupported identity",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            self.prepare_local_workspace(envelope, binding, artifacts, credentials)
                .await
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(CoreError::Unauthorized(
                "workspace preparation requires Linux",
            ))
        }
    }

    #[cfg(target_os = "linux")]
    async fn prepare_local_workspace(
        &self,
        envelope: &StartSessionEnvelope,
        binding: &WorkspaceBinding,
        artifacts: Option<&dyn orch_workspace_git::WorkspaceArtifactSource>,
        credentials: Option<&dyn orch_workspace_git::WorkspaceCredentialSource>,
    ) -> Result<(Option<WorkspacePrepared>, Option<StagedWorkspaceInput>), CoreError> {
        let path = Path::new(&binding.path);
        let mut probe = envelope.clone();
        let base = if binding.is_managed {
            if path.file_name().and_then(|s| s.to_str()) != Some(binding.workspace_id.as_str())
                || path
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str())
                    != Some(".gatehouse-workspaces")
            {
                return Err(CoreError::Unauthorized(
                    "managed workspace path does not match its ID",
                ));
            }
            path.parent()
                .and_then(Path::parent)
                .ok_or(CoreError::Unauthorized(
                    "managed workspace has no authorized root",
                ))?
        } else {
            path
        };
        probe.request.workspace = base.to_string_lossy().into_owned();
        self.policy.authorize_start(&probe, 0, 0)?;
        let marker = self.resolve_marker_path(base, binding)?;
        if let Some(mut recorded) = PlacementIdentity::load(&marker)? {
            recorded.ensure_binding(binding)?;
            if binding.storage_id.is_some() {
                recorded.advance_generation(&marker, binding)?;
            }
            let staged = self
                .stage_reused_workspace(envelope, path, &recorded)
                .await?;
            return Ok((recorded.prepared(), staged));
        }
        if !binding.is_create {
            return Err(CoreError::Conflict(
                "workspace placement identity is missing; recovery required",
            ));
        }
        let (git, mut staged) = if binding.git.is_some() {
            let (git, staged) = self
                .prepare_git_workspace(envelope, binding, base, artifacts, credentials)
                .await?;
            (Some(git), staged)
        } else {
            (None, None)
        };
        let directory = if git.is_some() {
            orch_filesystem::AssetRoot::new(path)?
        } else if binding.is_managed {
            orch_filesystem::AssetRoot::new(base)?.directory(
                &format!(".gatehouse-workspaces/{}", binding.workspace_id),
                true,
            )?
        } else {
            orch_filesystem::AssetRoot::new(path)?
        };
        self.align_container_workspace_owner(&envelope.request.execution, path)
            .await;
        if staged.is_none()
            && !envelope.request.execution.is_worker_identity()
            && !matches!(
                envelope.request.execution,
                ExecutionTarget::Kubernetes { .. }
            )
        {
            staged = Some(StagedWorkspaceInput::Directory {
                host_path: path.to_path_buf(),
            });
        }
        let (device, inode) = directory.identity()?;
        let recorded = PlacementIdentity {
            workspace_id: binding.workspace_id.clone(),
            placement_id: binding.placement_id.clone(),
            storage_id: binding.storage_id.clone(),
            generation: binding.generation,
            path: binding.path.clone(),
            device,
            inode,
            git,
        };
        recorded.publish(&marker)?;
        Ok((recorded.prepared(), staged))
    }

    #[cfg(target_os = "linux")]
    async fn stage_reused_workspace(
        &self,
        envelope: &StartSessionEnvelope,
        path: &Path,
        recorded: &PlacementIdentity,
    ) -> Result<Option<StagedWorkspaceInput>, CoreError> {
        match &envelope.request.execution {
            ExecutionTarget::Kubernetes { .. } => match &recorded.git {
                Some(git) => Ok(Some(
                    self.stage_reused_kubernetes_bundle(envelope, path, git)
                        .await?,
                )),
                None => Ok(None),
            },
            ExecutionTarget::Docker { .. }
            | ExecutionTarget::Podman { .. }
            | ExecutionTarget::Libvirt { .. }
            | ExecutionTarget::Firecracker { .. }
            | ExecutionTarget::Bwrap => {
                self.align_container_workspace_owner(&envelope.request.execution, path)
                    .await;
                Ok(Some(StagedWorkspaceInput::Directory {
                    host_path: path.to_path_buf(),
                }))
            }
            ExecutionTarget::Local { .. } | ExecutionTarget::Firemage => Ok(None),
        }
    }

    #[cfg(target_os = "linux")]
    async fn align_container_workspace_owner(&self, execution: &ExecutionTarget, path: &Path) {
        let (kind, uid, gid) = match execution {
            ExecutionTarget::Docker { uid, gid, .. } => (BackendKind::Docker, *uid, *gid),
            ExecutionTarget::Podman { uid, gid, .. } => (BackendKind::Podman, *uid, *gid),
            _ => return,
        };
        let Ok(backend) = self.backends.get(kind) else {
            return;
        };
        let identity = RuntimeIdentity::Unix {
            uid,
            gid,
            supplementary_groups: Vec::new(),
        };
        if let Ok(Some(host)) = backend.host_identity(&identity).await {
            chown_tree_no_follow(
                path,
                nix::unistd::Uid::from_raw(host.uid),
                nix::unistd::Gid::from_raw(host.gid),
            );
        }
    }

    #[cfg(target_os = "linux")]
    fn resolve_marker_path(
        &self,
        base: &Path,
        binding: &WorkspaceBinding,
    ) -> Result<std::path::PathBuf, CoreError> {
        let Some(storage_id) = &binding.storage_id else {
            return Ok(self
                .paths
                .root()
                .join(".control")
                .join(format!("workspace-{}.json", binding.placement_id)));
        };
        let expected_root =
            self.policy
                .shared_storage_roots
                .get(storage_id)
                .ok_or(CoreError::Unauthorized(
                    "shared storage root is not configured on this orchestrator",
                ))?;
        let actual_root = std::fs::canonicalize(base)
            .map_err(|error| CoreError::io("canonicalize shared storage root", error))?;
        if actual_root != *expected_root {
            return Err(CoreError::Unauthorized(
                "workspace path does not match configured shared storage root",
            ));
        }
        orch_filesystem::AssetRoot::new(&actual_root)?
            .directory(".gatehouse-workspaces", false)?
            .ensure_private()?;
        orch_filesystem::AssetRoot::new(&actual_root.join(".gatehouse-workspaces"))?
            .directory(".markers", false)?
            .ensure_private()?;
        Ok(actual_root
            .join(".gatehouse-workspaces")
            .join(".markers")
            .join(format!("workspace-{}.json", binding.placement_id)))
    }
}
