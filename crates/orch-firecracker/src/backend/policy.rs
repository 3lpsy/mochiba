use std::collections::BTreeSet;

use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    LaunchSpec, NetworkPolicy, RuntimeError, RuntimeIdentity, StagedWorkspaceInput,
};

use super::boot::resolve_machine_config;
use super::model::FirecrackerBackend;
use crate::config::BootSourceConfig;

impl FirecrackerBackend {
    pub(super) fn is_network_isolation_verified(&self) -> bool {
        self.config.is_network_isolation_enabled
            && self.config.network.is_some()
            && self.tap_manager.is_some()
            && self
                .network_enforcer
                .as_ref()
                .is_some_and(|enforcer| enforcer.is_verified())
    }

    pub(super) fn advertised_capabilities(&self) -> BTreeSet<RuntimeCapability> {
        use RuntimeCapability::{
            FilesystemIsolation, IndependentTermination, NetworkIsolation, ProcessExecution, Pty,
            ResourceLimits,
        };
        let mut caps = BTreeSet::from([
            ProcessExecution,
            IndependentTermination,
            FilesystemIsolation,
            ResourceLimits,
        ]);
        if self.is_network_isolation_verified() {
            caps.insert(NetworkIsolation);
        }
        if self.config.is_guest_pty_enabled {
            caps.insert(Pty);
        }
        caps
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn ensure_launch_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        spec.ensure_valid()?;
        if !spec
            .required_capabilities
            .is_subset(&self.advertised_capabilities())
        {
            return Err(RuntimeError::Unsupported(
                "required Firecracker runtime capability",
            ));
        }
        if !spec.auth_files.is_empty() {
            return Err(RuntimeError::Unsupported(
                "Firecracker native auth file delivery",
            ));
        }
        if !spec.mounts.is_empty() {
            return Err(RuntimeError::Unsupported("Firecracker host bind mounts"));
        }
        if !spec.published_ports.is_empty() && !self.config.is_port_forward_enabled {
            return Err(RuntimeError::Unsupported(
                "Firecracker published host ports are disabled",
            ));
        }
        if matches!(
            spec.staged_workspace,
            Some(StagedWorkspaceInput::Bundle { .. })
        ) {
            return Err(RuntimeError::Unsupported(
                "Firecracker requires a staged workspace directory, not an inline bundle",
            ));
        }
        if spec.resource_limits.pids.is_some() {
            return Err(RuntimeError::Unsupported("Firecracker guest PID limits"));
        }
        match spec.network {
            NetworkPolicy::None => {}
            NetworkPolicy::Loopback => {
                return Err(RuntimeError::Unsupported(
                    "Firecracker unsupported network policy",
                ));
            }
            NetworkPolicy::Policy => {
                if !self.is_network_isolation_verified() {
                    return Err(RuntimeError::Unsupported(
                        "Firecracker verified network isolation is not active",
                    ));
                }
                if spec.network_isolation.is_none() {
                    return Err(RuntimeError::invalid(
                        "network_isolation",
                        "NetworkPolicy::Policy requires a NetworkIsolationSpec",
                    ));
                }
            }
            NetworkPolicy::Outbound => {
                if self.config.network.is_none() || self.tap_manager.is_none() {
                    return Err(RuntimeError::Unsupported(
                        "Firecracker outbound network without TAP configuration",
                    ));
                }
            }
        }
        match &spec.identity {
            RuntimeIdentity::Current => {
                if !self.config.is_root_allowed {
                    return Err(RuntimeError::Unsupported(
                        "Firecracker implicit guest root identity",
                    ));
                }
            }
            RuntimeIdentity::Unix {
                uid,
                gid,
                supplementary_groups,
            } => {
                if !supplementary_groups.is_empty() {
                    return Err(RuntimeError::Unsupported(
                        "Firecracker supplementary groups",
                    ));
                }
                if !self.config.is_root_allowed && (*uid == 0 || *gid == 0) {
                    return Err(RuntimeError::Unsupported("Firecracker root guest identity"));
                }
            }
        }
        match &self.config.boot_source {
            BootSourceConfig::OciImage { default_image, .. } => {
                if spec.container_image.is_none() && default_image.is_none() {
                    return Err(RuntimeError::invalid(
                        "container_image",
                        "Firecracker OCI mode requires a pinned container image",
                    ));
                }
            }
            BootSourceConfig::ByoDrive { .. } => {
                if spec.container_image.is_some() {
                    return Err(RuntimeError::Unsupported(
                        "OCI container image override in BYO drive mode",
                    ));
                }
            }
        }
        let _ = resolve_machine_config(&self.config, spec)?;
        Ok(())
    }
}
