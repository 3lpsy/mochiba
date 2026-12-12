use std::time::Duration;

use gatehouse_wire::{
    EnsureValid, ExecutionTarget, HarnessCapabilities, HarnessKind, SessionIdentity,
};
use orch_runtime::{BackendKind, LaunchSpec, NetworkPolicy};

use crate::DriverError;
use crate::launch_spec::{apply_execution, insert_base_environment};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRequest {
    pub timeout: Duration,
    pub execution: ExecutionTarget,
}

impl Default for ProbeRequest {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
        }
    }
}

impl ProbeRequest {
    pub fn launch_spec(
        &self,
        backend: BackendKind,
        executable: impl Into<String>,
    ) -> Result<LaunchSpec, DriverError> {
        if self.timeout.is_zero() || self.timeout > Duration::from_mins(5) {
            return Err(DriverError::context(
                "probe.timeout",
                "must be between 1 nanosecond and 5 minutes",
            ));
        }
        self.execution.ensure_valid()?;
        let mut spec = LaunchSpec::new(executable, "/tmp", "/tmp");
        apply_execution(&mut spec, &self.execution, backend)?;
        insert_base_environment(&mut spec)?;
        spec.network = match backend {
            BackendKind::Local | BackendKind::Firemage | BackendKind::Kubernetes => {
                NetworkPolicy::Outbound
            }
            BackendKind::Docker
            | BackendKind::Podman
            | BackendKind::Libvirt
            | BackendKind::Firecracker
            | BackendKind::Bwrap => NetworkPolicy::None,
        };
        Ok(spec)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    pub harness: HarnessKind,
    pub executable: String,
    pub version: Option<String>,
    pub capabilities: HarnessCapabilities,
    pub warnings: Vec<String>,
}
