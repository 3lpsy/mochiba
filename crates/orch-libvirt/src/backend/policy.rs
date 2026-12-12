use std::sync::Arc;

use orch_network::NetworkEnforcer as _;
use orch_runtime::{
    ExecutionBackend as _, LaunchSpec, NetworkPolicy, RuntimeError, RuntimeIdentity,
};
use uuid::Uuid;

use super::inspection::destroy_domain_detached;
use super::model::LibvirtBackend;
use super::spawn::{ensure_media_available, resolve_memory_kib, resolve_vcpus};
use crate::config::{LibvirtBackendConfig, SupervisorTransport};
use crate::runner::CommandRunner;
use crate::xml::validate_and_canonicalize_mounts;

/// Triggers detached domain, nwfilter & artifact cleanup if `spawn()` is cancelled mid-flight.
pub(super) struct SpawnCleanupGuard {
    pub armed: bool,
    pub config: LibvirtBackendConfig,
    pub runner: Arc<dyn CommandRunner>,
    pub domain_name: String,
    pub domain_uuid: Uuid,
    pub nwfilter_name: Option<String>,
}

impl SpawnCleanupGuard {
    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SpawnCleanupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let config = self.config.clone();
        let runner = Arc::clone(&self.runner);
        let domain_name = self.domain_name.clone();
        let domain_uuid = self.domain_uuid;
        let nwfilter_name = self.nwfilter_name.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(destroy_domain_detached(
                config,
                runner,
                domain_name,
                domain_uuid,
                nwfilter_name,
            ));
        }
    }
}

pub(super) fn ensure_launch_supported(
    backend: &LibvirtBackend,
    spec: &LaunchSpec,
) -> Result<(), RuntimeError> {
    spec.ensure_valid()?;
    if !spec
        .required_capabilities
        .is_subset(&backend.capabilities())
    {
        return Err(RuntimeError::Unsupported(
            "required libvirt runtime capability",
        ));
    }
    if matches!(
        backend.config.supervisor_transport,
        SupervisorTransport::Vsock
    ) && !backend.supervisor_connector.is_vsock_supported()
    {
        return Err(RuntimeError::Unsupported(
            "libvirt vsock host transport is not supported",
        ));
    }
    if !spec.published_ports.is_empty() && !backend.config.is_port_forward_enabled {
        return Err(RuntimeError::Unsupported(
            "libvirt host port publication is disabled",
        ));
    }
    match spec.network {
        NetworkPolicy::Loopback => {
            return Err(RuntimeError::Unsupported(
                "libvirt unsupported network policy",
            ));
        }
        NetworkPolicy::Policy => {
            if !backend.enforcer.is_verified() || spec.network_isolation.is_none() {
                return Err(RuntimeError::Unsupported(
                    "libvirt policy network requires verified nwfilter isolation",
                ));
            }
        }
        NetworkPolicy::None | NetworkPolicy::Outbound => {}
    }
    if spec.resource_limits.pids.is_some() {
        return Err(RuntimeError::Unsupported(
            "libvirt per-session PID limits are not enforced",
        ));
    }
    match &spec.identity {
        RuntimeIdentity::Current => {
            return Err(RuntimeError::invalid(
                "identity",
                "libvirt sessions require an explicit guest UID and GID",
            ));
        }
        RuntimeIdentity::Unix {
            supplementary_groups,
            ..
        } if !supplementary_groups.is_empty() => {
            return Err(RuntimeError::Unsupported(
                "libvirt supplementary guest groups are not supported",
            ));
        }
        RuntimeIdentity::Unix { uid, gid, .. }
            if !backend.config.defaults.is_root_allowed && (*uid == 0 || *gid == 0) =>
        {
            return Err(RuntimeError::invalid(
                "identity",
                "root libvirt guest identity is disabled",
            ));
        }
        RuntimeIdentity::Unix { .. } => {}
    }
    validate_and_canonicalize_mounts(&spec.mounts)?;
    resolve_vcpus(backend, spec)?;
    resolve_memory_kib(backend, spec)?;
    ensure_media_available(&backend.config.image_source, spec)?;
    Ok(())
}

/// Derive the deterministic managed nwfilter name from a `gatehouse-<short>` domain name.
pub(super) fn derived_nwfilter_name(domain_name: &str) -> Option<String> {
    domain_name
        .strip_prefix("gatehouse-")
        .map(|short| format!("gatehouse-nwf-{short}"))
}
