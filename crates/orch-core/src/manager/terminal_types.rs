use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gatehouse_wire::{
    ExecutionTarget, NetworkAccess, RequestId, RuntimeCapability, RuntimeConstraints,
    SessionIdentity,
};
use orch_runtime::{PtySession, RuntimeIdentity};

use crate::{CoreError, receipt::ReceiptFingerprint};

pub(crate) struct TerminalContext {
    pub workspace: PathBuf,
    pub execution: ExecutionTarget,
    pub runtime: RuntimeConstraints,
}

impl TerminalContext {
    /// Local host identity guard used by host-side editor and git operations.
    pub(super) fn ensure_identity(&self) -> Result<RuntimeIdentity, CoreError> {
        let is_local = matches!(self.execution, ExecutionTarget::Local { .. });
        if self.runtime.network != NetworkAccess::Unrestricted
            || self.runtime.required.iter().any(|cap| {
                !(matches!(
                    cap,
                    RuntimeCapability::ProcessExecution
                        | RuntimeCapability::IndependentTermination
                        | RuntimeCapability::Pty
                ) || (is_local && *cap == RuntimeCapability::ServiceTunnels))
            })
        {
            return Err(CoreError::Unauthorized(
                "host operation is unsupported for this runtime policy",
            ));
        }
        match &self.execution {
            ExecutionTarget::Firemage => Ok(RuntimeIdentity::Current),
            ExecutionTarget::Local { identity } => Ok(match identity {
                SessionIdentity::Daemon => RuntimeIdentity::Current,
                SessionIdentity::Unix {
                    uid,
                    gid,
                    supplementary_groups,
                } => RuntimeIdentity::Unix {
                    uid: *uid,
                    gid: *gid,
                    supplementary_groups: supplementary_groups.clone(),
                },
            }),
            _ => Err(CoreError::Unauthorized(
                "host operation requires a local execution target",
            )),
        }
    }

    pub(super) fn pty_target(&self, session_home: &Path) -> (RuntimeIdentity, PathBuf, PathBuf) {
        match &self.execution {
            ExecutionTarget::Firemage => (
                RuntimeIdentity::Current,
                self.workspace.clone(),
                session_home.to_path_buf(),
            ),
            ExecutionTarget::Local { identity } => (
                match identity {
                    SessionIdentity::Daemon => RuntimeIdentity::Current,
                    SessionIdentity::Unix {
                        uid,
                        gid,
                        supplementary_groups,
                    } => RuntimeIdentity::Unix {
                        uid: *uid,
                        gid: *gid,
                        supplementary_groups: supplementary_groups.clone(),
                    },
                },
                self.workspace.clone(),
                session_home.to_path_buf(),
            ),
            ExecutionTarget::Bwrap => (
                RuntimeIdentity::Current,
                PathBuf::from("/workspace"),
                PathBuf::from("/home/agent"),
            ),
            ExecutionTarget::Docker { uid, gid, .. }
            | ExecutionTarget::Podman { uid, gid, .. }
            | ExecutionTarget::Kubernetes { uid, gid, .. }
            | ExecutionTarget::Libvirt { uid, gid, .. }
            | ExecutionTarget::Firecracker { uid, gid, .. } => (
                RuntimeIdentity::Unix {
                    uid: *uid,
                    gid: *gid,
                    supplementary_groups: Vec::new(),
                },
                PathBuf::from("/workspace"),
                PathBuf::from("/home/agent"),
            ),
        }
    }
}

pub(crate) struct ManagedTerminal {
    pub process: Arc<dyn PtySession>,
    pub(super) receipts: BTreeMap<RequestId, ReceiptFingerprint>,
}
