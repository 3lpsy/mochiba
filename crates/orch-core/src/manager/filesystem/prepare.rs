use crate::CoreError;
use crate::manager::SessionManager;

pub(crate) struct PreparedFilesystem(
    #[cfg(target_os = "linux")] pub(crate) Option<std::sync::Arc<orch_filesystem::LocalFilesystem>>,
);

impl SessionManager {
    pub(in crate::manager) async fn prepare_filesystem(
        &self,
        request: &gatehouse_wire::StartSessionRequest,
        workspace: &std::path::Path,
        backend: &dyn orch_runtime::ExecutionBackend,
    ) -> Result<PreparedFilesystem, CoreError> {
        use gatehouse_wire::SessionAction;
        let wants_create = request
            .allowed_actions
            .contains(&SessionAction::CreateFiles);
        let wants_write = request.allowed_actions.contains(&SessionAction::WriteFiles);
        let wants_delete = request
            .allowed_actions
            .contains(&SessionAction::DeleteFiles);
        let is_requested = wants_create
            || wants_write
            || wants_delete
            || request
                .allowed_actions
                .contains(&SessionAction::BrowseFiles);
        if !is_requested
            || matches!(
                request.execution,
                gatehouse_wire::ExecutionTarget::Kubernetes { .. }
                    | gatehouse_wire::ExecutionTarget::Firecracker { .. }
            )
        {
            return Ok(PreparedFilesystem(
                #[cfg(target_os = "linux")]
                None,
            ));
        }
        if workspace.starts_with(self.paths.root()) || self.paths.root().starts_with(workspace) {
            return Err(CoreError::Unauthorized(
                "browseable workspace overlaps orchestrator storage",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            let owner = if wants_create || wants_write || wants_delete {
                resolve_file_owner(&request.execution, backend).await?
            } else {
                None
            };
            let staging = self.paths.root().join(".control");
            let filesystem = match owner {
                Some(owner) => orch_filesystem::LocalFilesystem::new_with_staging_for_owner(
                    workspace,
                    request.session_id,
                    "workspace".into(),
                    wants_create,
                    &staging,
                    owner,
                )?
                .with_writes(&staging, wants_write)?
                .with_deletes_with_staging(&staging, wants_delete)?,
                None => orch_filesystem::LocalFilesystem::new(
                    workspace,
                    request.session_id,
                    "workspace".into(),
                    false,
                )?,
            };
            Ok(PreparedFilesystem(Some(std::sync::Arc::new(filesystem))))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = backend;
            Err(orch_filesystem::FilesystemError::Unsupported.into())
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn resolve_file_owner(
    execution: &gatehouse_wire::ExecutionTarget,
    backend: &dyn orch_runtime::ExecutionBackend,
) -> Result<Option<orch_filesystem::FileOwner>, CoreError> {
    use gatehouse_wire::{ExecutionTarget, SessionIdentity};
    use orch_runtime::{BackendKind, RuntimeError, RuntimeIdentity};

    let (expected_kind, identity) = match execution {
        ExecutionTarget::Firemage => (BackendKind::Firemage, RuntimeIdentity::Current),
        ExecutionTarget::Bwrap => (BackendKind::Bwrap, RuntimeIdentity::Current),
        ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        } => (BackendKind::Local, RuntimeIdentity::Current),
        ExecutionTarget::Local {
            identity:
                SessionIdentity::Unix {
                    uid,
                    gid,
                    supplementary_groups,
                },
        } => (
            BackendKind::Local,
            RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: supplementary_groups.clone(),
            },
        ),
        ExecutionTarget::Docker { uid, gid, .. } => (
            BackendKind::Docker,
            RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            },
        ),
        ExecutionTarget::Podman { uid, gid, .. } => (
            BackendKind::Podman,
            RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            },
        ),
        ExecutionTarget::Kubernetes { uid, gid, .. } => (
            BackendKind::Kubernetes,
            RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            },
        ),
        ExecutionTarget::Libvirt { uid, gid, .. } => (
            BackendKind::Libvirt,
            RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            },
        ),
        ExecutionTarget::Firecracker { uid, gid, .. } => (
            BackendKind::Firecracker,
            RuntimeIdentity::Unix {
                uid: *uid,
                gid: *gid,
                supplementary_groups: Vec::new(),
            },
        ),
    };
    if backend.kind() != expected_kind {
        return Err(CoreError::Unauthorized(
            "execution target does not match runtime backend",
        ));
    }
    match backend.host_identity(&identity).await {
        Ok(Some(host)) => Ok(Some(orch_filesystem::FileOwner {
            uid: host.uid,
            gid: host.gid,
        })),
        Ok(None) | Err(RuntimeError::Unsupported(_)) => Ok(None),
        Err(error) => Err(orch_driver::DriverError::from(error).into()),
    }
}
