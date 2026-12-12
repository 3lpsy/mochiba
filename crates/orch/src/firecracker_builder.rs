use std::sync::Arc;
use std::time::Duration;

use orch_config::{
    FirecrackerBootSource, FirewallEngine as ConfigFirewallEngine, OrchestratorConfig,
};
use orch_firecracker::{
    BootSourceConfig, FirecrackerBackend, FirecrackerBackendConfig, JailerConfig, TapNetworkConfig,
    VsockConfig,
};
use orch_network::{FirewallEngine, HostPacketEnforcer};

use crate::OrchestratorError;

/// Build the configured Firecracker microVM `ExecutionBackend`.
pub(crate) fn build_firecracker_backend(
    config: &OrchestratorConfig,
) -> Result<FirecrackerBackend, OrchestratorError> {
    let fc = &config.firecracker;
    let kernel_image_path = fc.kernel_image_path.clone().ok_or_else(|| {
        orch_runtime::RuntimeError::invalid(
            "firecracker.kernel_image_path",
            "is required when backend is firecracker",
        )
    })?;
    let boot_source = match &fc.boot_source {
        FirecrackerBootSource::OciImage {
            default_image,
            image_puller_bin,
            mkfs_ext4_bin,
        } => BootSourceConfig::OciImage {
            default_image: default_image.clone(),
            image_puller_bin: image_puller_bin.clone(),
            mkfs_ext4_bin: mkfs_ext4_bin.clone(),
        },
        FirecrackerBootSource::ByoDrive {
            rootfs_image_path,
            rootfs_image_sha256,
        } => BootSourceConfig::ByoDrive {
            rootfs_image_path: rootfs_image_path.clone().ok_or_else(|| {
                orch_runtime::RuntimeError::invalid(
                    "firecracker.rootfs_image_path",
                    "is required when Firecracker boot_mode is byo_drive",
                )
            })?,
            rootfs_image_sha256: rootfs_image_sha256.clone(),
        },
    };
    let jailer = fc.jailer_bin.as_ref().map(|jailer_bin| JailerConfig {
        jailer_bin: jailer_bin.clone(),
        uid: fc.jailer_uid.unwrap_or(fc.uid),
        gid: fc.jailer_gid.unwrap_or(fc.gid),
    });
    let network = fc.network.as_ref().map(|net| TapNetworkConfig {
        tap_prefix: net.tap_prefix.clone(),
        ip_helper_bin: net.ip_helper_bin.clone(),
    });
    let mut backend = FirecrackerBackend::new(FirecrackerBackendConfig {
        firecracker_bin: fc.firecracker_bin.clone(),
        jailer,
        state_dir: fc.state_dir.clone(),
        kernel_image_path,
        kernel_image_sha256: fc.kernel_image_sha256.clone(),
        boot_args: fc.boot_args.clone(),
        boot_source,
        mkfs_ext4_bin: fc.mkfs_ext4_bin.clone(),
        vcpu_count: fc.vcpu_count,
        memory_mib: fc.memory_mib,
        rootfs_size_mib: fc.rootfs_size_mib,
        scratch_size_mib: fc.scratch_size_mib,
        workspace_size_mib: fc.workspace_size_mib,
        vsock: VsockConfig {
            cid_min: fc.vsock.cid_min,
            cid_max: fc.vsock.cid_max,
            supervisor_port: fc.vsock.supervisor_port,
            port_forward_port: fc.vsock.port_forward_port,
        },
        network,
        is_network_isolation_enabled: fc.is_network_isolation_enabled,
        is_guest_pty_enabled: fc.is_guest_pty_enabled,
        is_port_forward_enabled: fc.is_port_forward_enabled,
        is_root_allowed: fc.is_root_allowed,
        shutdown_grace: config.shutdown_grace,
        socket_ready_timeout: Duration::from_secs(10),
    })?;
    if fc.is_network_isolation_enabled {
        let engine = match fc.firewall_engine {
            ConfigFirewallEngine::Nftables => FirewallEngine::Nftables,
            ConfigFirewallEngine::Iptables => FirewallEngine::Iptables,
        };
        backend = backend.with_network_enforcer(Arc::new(HostPacketEnforcer::new(
            engine,
            fc.firewall_bin.clone(),
        )));
    }
    Ok(backend)
}
