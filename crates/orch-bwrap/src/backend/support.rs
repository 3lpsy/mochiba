use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    EnvironmentValue, LaunchSpec, Mount, NetworkIsolationSpec, NetworkPolicy, ResourceLimits,
    RuntimeError, RuntimeIdentity,
};
use tokio::sync::Mutex;

use crate::args::ensure_mount_targets_safe;
use crate::config::BwrapBackendConfig;
use crate::process::{BwrapProcess, BwrapPtySession};

/// Metadata retained for each active bubblewrap sandbox to support hardened interactive PTYs.
#[derive(Clone)]
pub(super) struct ActiveSandbox {
    pub(super) process: Arc<BwrapProcess>,
    pub(super) sandbox_state_dir: PathBuf,
    pub(super) mounts: Vec<Mount>,
    pub(super) network: NetworkPolicy,
    pub(super) network_isolation: Option<NetworkIsolationSpec>,
    pub(super) egress_env: Vec<(String, EnvironmentValue)>,
    pub(super) uds_socket_dir: Option<PathBuf>,
    pub(super) uds_outbound_mappings: Vec<String>,
    pub(super) limits: ResourceLimits,
    pub(super) outbound_ports: Vec<u16>,
    pub(super) ptys: Arc<Mutex<Vec<Weak<BwrapPtySession>>>>,
}

/// Validate a `LaunchSpec` against bubblewrap capabilities, mount safety, and network policy.
pub(super) fn ensure_launch_supported(
    config: &BwrapBackendConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
    is_network_isolation_verified: bool,
    spec: &LaunchSpec,
) -> Result<(), RuntimeError> {
    spec.ensure_valid()?;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (config, capabilities, is_network_isolation_verified);
        Err(RuntimeError::Unsupported("bubblewrap requires Linux"))
    }
    #[cfg(target_os = "linux")]
    {
        if !spec.required_capabilities.is_subset(capabilities) {
            return Err(RuntimeError::Unsupported("required runtime capability"));
        }
        if spec.container_image.is_some() {
            return Err(RuntimeError::Unsupported(
                "container images are not supported by the bubblewrap backend",
            ));
        }
        if spec.resource_limits.cpu_cores.is_some() {
            return Err(RuntimeError::Unsupported(
                "CPU core limits are not supported by the bubblewrap backend",
            ));
        }
        if spec.identity != RuntimeIdentity::Current {
            return Err(RuntimeError::Unsupported(
                "bubblewrap runs under the orchestrator's unprivileged current identity",
            ));
        }
        ensure_mount_targets_safe(&spec.mounts, &config.ro_bind_paths)?;
        if spec.mounts.is_empty()
            && (spec.working_directory != Path::new("/tmp")
                || spec.home_directory != Path::new("/tmp"))
        {
            return Err(RuntimeError::invalid(
                "mounts",
                "bubblewrap sessions require explicit workspace/home mounts unless probing /tmp",
            ));
        }
        match spec.network {
            NetworkPolicy::None | NetworkPolicy::Loopback => {
                if !spec.published_ports.is_empty() {
                    return Err(RuntimeError::Unsupported(
                        "published ports are not supported when network access is disabled or loopback-only",
                    ));
                }
            }
            NetworkPolicy::Outbound => {}
            NetworkPolicy::Policy => {
                if !is_network_isolation_verified {
                    return Err(RuntimeError::Unsupported(
                        "bubblewrap network isolation is not verified",
                    ));
                }
                let isolation =
                    spec.network_isolation
                        .as_ref()
                        .ok_or(RuntimeError::Unsupported(
                            "network policy requires verified network isolation metadata",
                        ))?;
                if !isolation.proxy_address.ip().is_loopback()
                    || isolation
                        .extra_allowed_tcp
                        .iter()
                        .any(|addr| !addr.ip().is_loopback())
                {
                    return Err(RuntimeError::invalid(
                        "network_isolation",
                        "bubblewrap policy mode requires loopback proxy endpoints",
                    ));
                }
            }
        }
        Ok(())
    }
}
