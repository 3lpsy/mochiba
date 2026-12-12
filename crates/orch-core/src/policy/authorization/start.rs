use std::path::Path;

use gatehouse_wire::{ExecutionTarget, SessionIdentity, StartSessionEnvelope};
use orch_runtime::BackendKind;

use crate::CoreError;
use crate::policy::model::{AuthorizedPaths, OrchestratorPolicy, canonicalize};

impl OrchestratorPolicy {
    pub(crate) fn authorize_start(
        &self,
        envelope: &StartSessionEnvelope,
        session_count: usize,
        harness_count: usize,
    ) -> Result<AuthorizedPaths, CoreError> {
        let requested = &envelope.request.options.runtime;
        if !self.runtime.required.is_subset(&requested.required) {
            return Err(CoreError::Unauthorized(
                "runtime requirements are weaker than the profile",
            ));
        }
        if self.runtime.network != gatehouse_wire::NetworkAccess::Unrestricted
            && requested.network != self.runtime.network
            && requested.network != gatehouse_wire::NetworkAccess::Disabled
        {
            return Err(CoreError::Unauthorized(
                "network access exceeds the profile",
            ));
        }
        if !self
            .allowed_profile_ids
            .contains(&envelope.request.profile_id)
        {
            return Err(CoreError::Unauthorized(
                "orchestrator profile is not assigned",
            ));
        }
        if !self.allowed_harnesses.contains(&envelope.request.harness) {
            return Err(CoreError::Unauthorized("harness is outside the profile"));
        }
        if !envelope
            .request
            .allowed_actions
            .is_subset(&self.allowed_actions)
        {
            return Err(CoreError::Unauthorized("actions exceed the profile"));
        }
        if !self
            .allowed_approval_policies
            .contains(&envelope.request.options.approval_policy)
        {
            return Err(CoreError::Unauthorized(
                "approval policy is outside the profile",
            ));
        }
        if session_count >= self.max_sessions
            || self
                .harness_limits
                .get(&envelope.request.harness)
                .is_some_and(|limit| harness_count >= *limit)
        {
            return Err(CoreError::CapacityExhausted);
        }
        self.ensure_execution_allowed(&envelope.request.execution)?;
        let requested_workspace = Path::new(&envelope.request.workspace);
        if !requested_workspace.is_absolute() {
            return Err(CoreError::Unauthorized("workspace must be absolute"));
        }
        let workspace = canonicalize(requested_workspace)?;
        if !self.is_path_allowed(&workspace) {
            return Err(CoreError::Unauthorized("workspace is outside the profile"));
        }
        let additional_directories = envelope
            .request
            .options
            .additional_directories
            .iter()
            .map(|directory| self.authorize_additional_directory(&workspace, directory))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(AuthorizedPaths {
            workspace,
            additional_directories,
        })
    }

    fn authorize_additional_directory(
        &self,
        workspace: &Path,
        requested: &str,
    ) -> Result<String, CoreError> {
        let requested = Path::new(requested);
        let requested = if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            workspace.join(requested)
        };
        let directory = canonicalize(&requested)?;
        if !self.is_path_allowed(&directory) {
            return Err(CoreError::Unauthorized(
                "additional directory is outside the profile",
            ));
        }
        directory
            .to_str()
            .map(str::to_owned)
            .ok_or(CoreError::Unauthorized(
                "additional directory must be valid UTF-8",
            ))
    }

    fn ensure_execution_allowed(&self, execution: &ExecutionTarget) -> Result<(), CoreError> {
        let backend = match execution {
            ExecutionTarget::Firemage => {
                self.ensure_local_identity(&SessionIdentity::Daemon)?;
                BackendKind::Firemage
            }
            ExecutionTarget::Bwrap => BackendKind::Bwrap,
            ExecutionTarget::Firecracker { image, uid, gid } => {
                if !self.is_root_allowed && (*uid == 0 || *gid == 0) {
                    return Err(CoreError::Unauthorized(
                        "root Firecracker guest identity is disabled",
                    ));
                }
                match image {
                    Some(image) => {
                        if !self.allowed_images.contains(image) {
                            return Err(CoreError::Unauthorized(
                                "Firecracker image is outside the profile",
                            ));
                        }
                    }
                    None if !self.allowed_images.is_empty() => {
                        return Err(CoreError::Unauthorized(
                            "Firecracker OCI profile requires an explicit allowed image",
                        ));
                    }
                    None => {}
                }
                BackendKind::Firecracker
            }
            ExecutionTarget::Local { identity } => {
                self.ensure_local_identity(identity)?;
                BackendKind::Local
            }
            ExecutionTarget::Docker { image, uid, gid }
            | ExecutionTarget::Podman { image, uid, gid } => {
                if !self.is_root_allowed && (*uid == 0 || *gid == 0) {
                    return Err(CoreError::Unauthorized(
                        "root container identity is disabled",
                    ));
                }
                if !self.allowed_images.contains(image) {
                    return Err(CoreError::Unauthorized(
                        "container image is outside the profile",
                    ));
                }
                if matches!(execution, ExecutionTarget::Podman { .. }) {
                    BackendKind::Podman
                } else {
                    BackendKind::Docker
                }
            }
            ExecutionTarget::Kubernetes { image, uid, gid } => {
                if *uid == 0 || *gid == 0 {
                    return Err(CoreError::Unauthorized(
                        "Kubernetes pods require a non-root identity",
                    ));
                }
                if !self.allowed_images.contains(image) {
                    return Err(CoreError::Unauthorized(
                        "container image is outside the profile",
                    ));
                }
                BackendKind::Kubernetes
            }
            ExecutionTarget::Libvirt { image, uid, gid } => {
                if !self.is_root_allowed && (*uid == 0 || *gid == 0) {
                    return Err(CoreError::Unauthorized(
                        "root libvirt guest identity is disabled",
                    ));
                }
                match image {
                    Some(image) => {
                        if !self.allowed_images.contains(image) {
                            return Err(CoreError::Unauthorized(
                                "libvirt image is outside the profile",
                            ));
                        }
                    }
                    None => {
                        if !self.allowed_images.is_empty() {
                            return Err(CoreError::Unauthorized(
                                "libvirt launch requires an explicitly allowlisted image",
                            ));
                        }
                    }
                }
                BackendKind::Libvirt
            }
        };
        if !self.allowed_backends.contains(&backend) {
            return Err(CoreError::Unauthorized(
                "execution backend is outside the profile",
            ));
        }
        Ok(())
    }

    fn ensure_local_identity(&self, identity: &SessionIdentity) -> Result<(), CoreError> {
        match identity {
            SessionIdentity::Daemon if self.is_daemon_identity_allowed => Ok(()),
            SessionIdentity::Unix {
                uid,
                gid,
                supplementary_groups,
            } if self.allowed_local_uids.contains(uid)
                && self.allowed_local_gids.contains(gid)
                && supplementary_groups
                    .iter()
                    .all(|group| self.allowed_local_gids.contains(group))
                && (self.is_root_allowed
                    || (*uid != 0 && *gid != 0 && !supplementary_groups.contains(&0))) =>
            {
                Ok(())
            }
            _ => Err(CoreError::Unauthorized(
                "local identity is outside the profile",
            )),
        }
    }

    fn is_path_allowed(&self, path: &Path) -> bool {
        self.allowed_workspace_roots
            .iter()
            .chain(self.shared_storage_roots.values())
            .any(|root| path.starts_with(root))
    }
}
