use std::path::Path;

use gatehouse_wire::{ExecutionTarget, SessionIdentity};

use super::SessionManager;
use crate::CoreError;

impl SessionManager {
    pub(super) fn ensure_fresh_home(home: &Path) -> Result<(), CoreError> {
        match std::fs::symlink_metadata(home) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(CoreError::Conflict(
                "session home already exists or is unavailable",
            )),
        }
    }

    pub(super) fn prepare_home_identity(
        execution: &ExecutionTarget,
        home: &Path,
    ) -> Result<(), CoreError> {
        let (uid, gid) = match execution {
            ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            }
            | ExecutionTarget::Firemage
            | ExecutionTarget::Kubernetes { .. }
            | ExecutionTarget::Libvirt { .. }
            | ExecutionTarget::Firecracker { .. }
            | ExecutionTarget::Bwrap => return Ok(()),
            ExecutionTarget::Local {
                identity: SessionIdentity::Unix { uid, gid, .. },
            }
            | ExecutionTarget::Docker { uid, gid, .. }
            | ExecutionTarget::Podman { uid, gid, .. } => (*uid, *gid),
        };
        orch_assets::ensure_home_identity(home, uid, gid)?;
        Ok(())
    }
}
