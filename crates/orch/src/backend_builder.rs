use std::sync::Arc;
use std::time::Duration;

use orch_config::{
    BackendSelection, DockerNetwork, FirewallEngine as ConfigFirewallEngine, KubernetesDnsPolicy,
    LibvirtImageSource, LibvirtSupervisorTransport, OrchestratorConfig,
};
use orch_docker::{DockerBackend, DockerBackendConfig};
use orch_kubernetes::{KubernetesBackend, KubernetesBackendConfig, PodDnsPolicy};
use orch_libvirt::{
    DomainDefaults, ImageSourceMode, LibvirtBackend, LibvirtBackendConfig, SupervisorTransport,
    ToolPaths,
};
use orch_network::{FirewallEngine, HostPacketEnforcer};
use orch_runtime::{ExecutionBackend, ResourceLimits};
use orch_runtime_local::{LocalBackend, LocalBackendConfig};

use crate::OrchestratorError;

/// Construct an execution backend synchronously (without running async network verification probes).
pub fn build_execution_backend(
    config: &OrchestratorConfig,
) -> Result<Arc<dyn ExecutionBackend>, OrchestratorError> {
    match config.backend {
        BackendSelection::Firemage => Ok(Arc::new(orch_firemage::FiremageBackend::discover()?)),
        BackendSelection::Firecracker => Ok(Arc::new(
            crate::firecracker_builder::build_firecracker_backend(config)?,
        )),
        BackendSelection::Bwrap => Ok(Arc::new(crate::bwrap_builder::build_bwrap_backend(config)?)),
        BackendSelection::Local => Ok(Arc::new(build_local_backend(config))),
        BackendSelection::Libvirt => Ok(Arc::new(build_libvirt_backend(config)?)),
        BackendSelection::Docker => Ok(Arc::new(build_docker_backend(config)?)),
        BackendSelection::Podman => Ok(Arc::new(build_podman_backend(config)?)),
        BackendSelection::Kubernetes => Ok(Arc::new(build_kubernetes_backend(config)?)),
    }
}

/// Construct an execution backend once and run startup network isolation verification probes.
/// Share the returned `Arc` across `SessionManager` and `ControlLoop` to prevent capability split-brain.
pub async fn build_and_verify_execution_backend(
    config: &OrchestratorConfig,
) -> Result<Arc<dyn ExecutionBackend>, OrchestratorError> {
    match config.backend {
        BackendSelection::Firemage => Ok(Arc::new(orch_firemage::FiremageBackend::discover()?)),
        BackendSelection::Local => Ok(Arc::new(build_local_backend(config))),
        BackendSelection::Docker => {
            let backend = build_docker_backend(config)?;
            if let Err(error) = backend.verify_network_isolation().await {
                tracing::warn!(%error, "Docker network isolation verification failed; capability not advertised");
            }
            Ok(Arc::new(backend))
        }
        BackendSelection::Podman => {
            let backend = build_podman_backend(config)?;
            if let Err(error) = backend.verify_network_isolation().await {
                tracing::warn!(%error, "Podman network isolation verification failed; capability not advertised");
            }
            Ok(Arc::new(backend))
        }
        BackendSelection::Kubernetes => {
            let backend = build_kubernetes_backend(config)?;
            if let Err(error) = backend.verify_network_isolation().await {
                tracing::warn!(%error, "Kubernetes NetworkPolicy verification failed; capability not advertised");
            }
            Ok(Arc::new(backend))
        }
        BackendSelection::Libvirt => {
            let backend = build_libvirt_backend(config)?;
            if let Err(error) = backend.verify_network_isolation().await {
                tracing::warn!(%error, "libvirt nwfilter verification failed; capability not advertised");
            }
            Ok(Arc::new(backend))
        }
        BackendSelection::Firecracker => {
            let backend = crate::firecracker_builder::build_firecracker_backend(config)?;
            if let Err(error) = backend.verify_network_isolation().await {
                tracing::warn!(%error, "Firecracker TAP firewall verification failed; capability not advertised");
            }
            Ok(Arc::new(backend))
        }
        BackendSelection::Bwrap => {
            let backend = crate::bwrap_builder::build_bwrap_backend(config)?;
            if let Err(error) = backend.verify_runtime().await {
                tracing::warn!(%error, "bubblewrap runtime verification failed; PTY capability not advertised");
            }
            if let Err(error) = backend.verify_network_isolation().await {
                tracing::warn!(%error, "bubblewrap network isolation verification failed; capability not advertised");
            }
            Ok(Arc::new(backend))
        }
    }
}

fn build_local_backend(config: &OrchestratorConfig) -> LocalBackend {
    LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: config.local.is_current_identity_allowed,
        is_root_allowed: config.local.is_root_allowed,
        allowed_uids: config.local.allowed_uids.clone(),
        allowed_gids: config.local.allowed_gids.clone(),
    })
}

fn container_backend_config(config: &OrchestratorConfig) -> DockerBackendConfig {
    let outbound_network = match config.container().network {
        DockerNetwork::None => "none",
        DockerNetwork::Bridge => "bridge",
    };
    DockerBackendConfig {
        identity_mapping: orch_docker::ContainerIdentityMapping::Host,
        executable: config.container().executable.clone(),
        state_directory: config
            .data_dir
            .join(if config.backend == BackendSelection::Podman {
                "podman"
            } else {
                "docker"
            }),
        outbound_network: outbound_network.to_owned(),
        default_limits: ResourceLimits {
            memory_bytes: Some(config.container().memory_bytes),
            cpu_cores: Some(config.container().cpu_cores),
            pids: Some(config.container().pids),
        },
        tmpfs_bytes: config.container().tmpfs_bytes,
    }
}

fn build_docker_backend(config: &OrchestratorConfig) -> Result<DockerBackend, OrchestratorError> {
    let mut backend = DockerBackend::new(container_backend_config(config))?;
    if config.container().is_network_isolation_enabled {
        backend = backend.with_network_enforcer(host_enforcer(
            config.container().firewall_engine,
            config.container().firewall_bin.clone(),
        ));
    }
    Ok(backend)
}

fn build_podman_backend(
    config: &OrchestratorConfig,
) -> Result<orch_podman::PodmanBackend, OrchestratorError> {
    let mut backend = orch_podman::PodmanBackend::new(container_backend_config(config))?;
    if config.container().is_network_isolation_enabled {
        backend = backend.with_network_enforcer(host_enforcer(
            config.container().firewall_engine,
            config.container().firewall_bin.clone(),
        ));
    }
    Ok(backend)
}

fn host_enforcer(
    engine: ConfigFirewallEngine,
    binary: Option<std::path::PathBuf>,
) -> Arc<dyn orch_network::NetworkEnforcer> {
    let mapped = match engine {
        ConfigFirewallEngine::Nftables => FirewallEngine::Nftables,
        ConfigFirewallEngine::Iptables => FirewallEngine::Iptables,
    };
    Arc::new(HostPacketEnforcer::new(mapped, binary))
}

fn build_libvirt_backend(config: &OrchestratorConfig) -> Result<LibvirtBackend, OrchestratorError> {
    let lv = &config.libvirt;
    let image_source = match lv.image_source {
        LibvirtImageSource::OciContainer => ImageSourceMode::OciContainer {
            kernel_path: lv.kernel_path.clone().ok_or_else(|| {
                orch_runtime::RuntimeError::invalid(
                    "libvirt.kernel_path",
                    "OCI container image mode requires a configured kernel path",
                )
            })?,
            initrd_path: lv.initrd_path.clone(),
            kernel_cmdline: lv.kernel_cmdline.clone(),
            default_image: lv.default_image.clone(),
        },
        LibvirtImageSource::VmDisk => ImageSourceMode::VmDisk {
            base_disk_image: lv.base_disk_image.clone(),
            default_disk_blob: lv.default_image.clone(),
        },
    };
    let supervisor_transport = match lv.supervisor_transport {
        LibvirtSupervisorTransport::VirtioSerial => SupervisorTransport::VirtioSerial {
            socket_directory: lv.supervisor_socket_dir.clone(),
        },
        LibvirtSupervisorTransport::Vsock => SupervisorTransport::Vsock,
    };
    let backend_config = LibvirtBackendConfig {
        connection_uri: lv.connection_uri.clone(),
        state_directory: lv.state_directory.clone(),
        network: lv.network.clone(),
        nwfilter: lv.nwfilter.clone(),
        is_network_isolation_enabled: lv.is_network_isolation_enabled,
        is_guest_pty_enabled: lv.is_guest_pty_enabled,
        is_port_forward_enabled: lv.is_port_forward_enabled,
        image_source,
        supervisor_transport,
        defaults: DomainDefaults {
            vcpus: lv.vcpus,
            memory_bytes: lv.memory_bytes,
            disk_bytes: lv.disk_bytes,
            uid: lv.uid,
            gid: lv.gid,
            is_root_allowed: lv.is_root_allowed,
        },
        tools: ToolPaths {
            virsh: lv.virsh_executable.clone(),
            qemu_img: lv.qemu_img_executable.clone(),
            oci_tool: lv.oci_tool_executable.clone(),
            mkfs_ext4: lv.mkfs_ext4_executable.clone(),
            seed_tool: lv.seed_tool_executable.clone(),
        },
    };
    Ok(LibvirtBackend::new(backend_config)?)
}

fn build_kubernetes_backend(
    config: &OrchestratorConfig,
) -> Result<KubernetesBackend, OrchestratorError> {
    let api_url = config.kubernetes.api_url.clone().ok_or_else(|| {
        orch_runtime::RuntimeError::invalid(
            "kubernetes.api_url",
            "is required when Kubernetes backend is selected",
        )
    })?;
    let dns_policy = match config.kubernetes.dns_policy {
        KubernetesDnsPolicy::ClusterFirst => PodDnsPolicy::ClusterFirst,
        KubernetesDnsPolicy::Default => PodDnsPolicy::Default,
        KubernetesDnsPolicy::None => PodDnsPolicy::None,
    };
    let backend_config = KubernetesBackendConfig {
        api_url,
        namespace: config.kubernetes.namespace.clone(),
        token_file: config.kubernetes.token_file.clone(),
        ca_file: config.kubernetes.ca_file.clone(),
        default_image: config.kubernetes.default_image.clone(),
        default_limits: ResourceLimits {
            memory_bytes: Some(config.kubernetes.memory_bytes),
            cpu_cores: Some(config.kubernetes.cpu_cores),
            pids: None,
        },
        ephemeral_storage_bytes: config.kubernetes.ephemeral_storage_bytes,
        tmpfs_bytes: config.kubernetes.tmpfs_bytes,
        runtime_class_name: config.kubernetes.runtime_class_name.clone(),
        service_account_name: config.kubernetes.service_account_name.clone(),
        dns_policy,
        dns_nameservers: config.kubernetes.dns_nameservers.clone(),
        dns_searches: config.kubernetes.dns_searches.clone(),
        image_pull_secrets: config.kubernetes.image_pull_secrets.clone(),
        active_deadline_seconds: config.kubernetes.active_deadline_seconds,
        termination_grace_seconds: config.kubernetes.termination_grace_seconds,
        startup_timeout: Duration::from_secs(60),
        destroy_timeout: Duration::from_secs(30),
        poll_interval: Duration::from_millis(200),
        is_network_policy_enforcement_enabled: config
            .kubernetes
            .is_network_policy_enforcement_enabled,
        is_network_policy_cluster_dns_allowed: config
            .kubernetes
            .is_network_policy_cluster_dns_allowed,
        is_exec_pty_enabled: config.kubernetes.is_exec_pty_enabled,
        is_port_forward_enabled: config.kubernetes.is_port_forward_enabled,
        workspace_secret_max_bytes: config.kubernetes.workspace_secret_max_bytes,
    };
    Ok(KubernetesBackend::new(backend_config)?)
}
