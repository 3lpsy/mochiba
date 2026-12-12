use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

pub use gatehouse_cli::{
    BackendSelection, ContainerIdentityMapping, DockerNetwork, LibvirtImageSource,
    LibvirtSupervisorTransport, PlacementSelection,
};
use gatehouse_wire::HarnessKind;

use crate::{BwrapRuntimeConfig, FirecrackerRuntimeConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalConfig {
    pub is_current_identity_allowed: bool,
    pub is_root_allowed: bool,
    pub allowed_uids: BTreeSet<u32>,
    pub allowed_gids: BTreeSet<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DockerConfig {
    pub identity_mapping: ContainerIdentityMapping,
    pub executable: String,
    pub default_image: Option<String>,
    pub network: DockerNetwork,
    pub is_network_isolation_enabled: bool,
    pub firewall_engine: crate::FirewallEngine,
    pub firewall_bin: Option<PathBuf>,
    pub memory_bytes: u64,
    pub cpu_cores: f64,
    pub pids: u32,
    pub tmpfs_bytes: u64,
    pub uid: u32,
    pub gid: u32,
    pub is_root_allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct LibvirtRuntimeConfig {
    pub connection_uri: String,
    pub state_directory: PathBuf,
    pub network: String,
    pub nwfilter: Option<String>,
    pub is_network_isolation_enabled: bool,
    pub is_guest_pty_enabled: bool,
    pub is_port_forward_enabled: bool,
    pub image_source: LibvirtImageSource,
    pub default_image: Option<String>,
    pub base_disk_image: Option<PathBuf>,
    pub kernel_path: Option<PathBuf>,
    pub initrd_path: Option<PathBuf>,
    pub kernel_cmdline: String,
    pub vcpus: u16,
    pub memory_bytes: u64,
    pub disk_bytes: u64,
    pub uid: u32,
    pub gid: u32,
    pub is_root_allowed: bool,
    pub supervisor_transport: LibvirtSupervisorTransport,
    pub supervisor_socket_dir: PathBuf,
    pub virsh_executable: String,
    pub qemu_img_executable: String,
    pub oci_tool_executable: String,
    pub mkfs_ext4_executable: String,
    pub seed_tool_executable: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessConfig {
    pub is_enabled: bool,
    pub executable: String,
    pub docker_image: Option<String>,
}

impl HarnessConfig {
    pub fn image<'a>(&'a self, docker: &'a DockerConfig) -> Option<&'a str> {
        self.docker_image
            .as_deref()
            .or(docker.default_image.as_deref())
    }

    pub fn kubernetes_image<'a>(
        &'a self,
        kubernetes: &'a crate::KubernetesRuntimeConfig,
    ) -> Option<&'a str> {
        self.docker_image
            .as_deref()
            .or(kubernetes.default_image.as_deref())
    }

    pub fn libvirt_image<'a>(&'a self, libvirt: &'a LibvirtRuntimeConfig) -> Option<&'a str> {
        match libvirt.image_source {
            LibvirtImageSource::OciContainer => self
                .docker_image
                .as_deref()
                .or(libvirt.default_image.as_deref()),
            LibvirtImageSource::VmDisk => libvirt.default_image.as_deref(),
        }
    }

    pub fn firecracker_image<'a>(&'a self, fc: &'a FirecrackerRuntimeConfig) -> Option<&'a str> {
        match &fc.boot_source {
            crate::FirecrackerBootSource::OciImage { default_image, .. } => {
                self.docker_image.as_deref().or(default_image.as_deref())
            }
            crate::FirecrackerBootSource::ByoDrive { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeHarnessConfig {
    pub harness: HarnessConfig,
    pub max_line_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeHarnessConfig {
    pub harness: HarnessConfig,
    pub startup_timeout: Duration,
    pub request_timeout: Duration,
    pub container_port: u16,
    pub max_sse_reconnects: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessConfigs {
    pub antigravity: HarnessConfig,
    pub codex: HarnessConfig,
    pub claude: ClaudeHarnessConfig,
    pub opencode: OpenCodeHarnessConfig,
}

impl HarnessConfigs {
    pub fn builtin(&self, harness: HarnessKind) -> Option<&HarnessConfig> {
        match harness {
            HarnessKind::Antigravity => Some(&self.antigravity),
            HarnessKind::Codex => Some(&self.codex),
            HarnessKind::Claude => Some(&self.claude.harness),
            HarnessKind::OpenCode => Some(&self.opencode.harness),
            HarnessKind::Acp => None,
        }
    }

    pub fn is_harness_enabled(&self, harness: HarnessKind, acp: &crate::AcpConfig) -> bool {
        match self.builtin(harness) {
            Some(cfg) => cfg.is_enabled,
            None => acp.is_any_enabled(),
        }
    }

    pub fn enabled_harnesses(&self, acp: &crate::AcpConfig) -> Vec<HarnessKind> {
        HarnessKind::ALL
            .into_iter()
            .filter(|harness| self.is_harness_enabled(*harness, acp))
            .collect()
    }

    pub fn allowed_images_for_backend(&self, config: &OrchestratorConfig) -> BTreeSet<String> {
        let mut images = HarnessKind::ALL
            .into_iter()
            .filter_map(|harness| self.builtin(harness))
            .filter_map(|harness_config| match config.backend {
                BackendSelection::Kubernetes => harness_config.kubernetes_image(&config.kubernetes),
                BackendSelection::Libvirt => harness_config.libvirt_image(&config.libvirt),
                BackendSelection::Firecracker => {
                    harness_config.firecracker_image(&config.firecracker)
                }
                _ => harness_config.image(config.container()),
            })
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        for agent in config.acp.enabled_agents() {
            let image = match config.backend {
                BackendSelection::Kubernetes => agent.kubernetes_image(&config.kubernetes),
                BackendSelection::Libvirt => agent.libvirt_image(&config.libvirt),
                BackendSelection::Firecracker => agent.firecracker_image(&config.firecracker),
                _ => agent.docker_image(config.container()),
            };
            if let Some(image) = image {
                images.insert(image.to_owned());
            }
        }
        if config.backend == BackendSelection::Firecracker
            && let Some(default_image) = config.firecracker.boot_source.default_oci_image()
        {
            images.insert(default_image.to_owned());
        }
        images
    }

    pub fn image_for_target<'a>(
        &'a self,
        harness: HarnessKind,
        acp_agent_id: Option<&str>,
        config: &'a OrchestratorConfig,
    ) -> Option<&'a str> {
        if let Some(cfg) = self.builtin(harness) {
            return match config.backend {
                BackendSelection::Kubernetes => cfg.kubernetes_image(&config.kubernetes),
                BackendSelection::Libvirt => cfg.libvirt_image(&config.libvirt),
                BackendSelection::Firecracker => cfg.firecracker_image(&config.firecracker),
                _ => cfg.image(config.container()),
            };
        }
        let agent = match acp_agent_id {
            Some(id) => config.acp.agents.get(id).filter(|a| a.is_enabled)?,
            None => config.acp.enabled_agents().next()?,
        };
        match config.backend {
            BackendSelection::Kubernetes => agent.kubernetes_image(&config.kubernetes),
            BackendSelection::Libvirt => agent.libvirt_image(&config.libvirt),
            BackendSelection::Firecracker => agent.firecracker_image(&config.firecracker),
            _ => agent.docker_image(config.container()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrchestratorConfig {
    pub data_dir: PathBuf,
    pub session_home_root: PathBuf,
    pub backend: BackendSelection,
    pub placement: Option<PlacementSelection>,
    pub allowed_workspace_roots: Vec<PathBuf>,
    pub shared_storage_roots: BTreeMap<String, PathBuf>,
    pub workspace_git_origins: Vec<String>,
    pub workspace_git_ca_file: Option<PathBuf>,
    pub workspace_git_ssh_known_hosts_file: Option<PathBuf>,
    pub agent_tools_endpoint: Option<url::Url>,
    pub agent_tools_ca_file: Option<PathBuf>,
    pub mcp_bridge_executable: Option<PathBuf>,
    pub max_sessions: usize,
    pub shutdown_grace: Duration,
    pub local: LocalConfig,
    pub docker: DockerConfig,
    pub podman: DockerConfig,
    pub kubernetes: crate::KubernetesRuntimeConfig,
    pub libvirt: LibvirtRuntimeConfig,
    pub firecracker: FirecrackerRuntimeConfig,
    pub bwrap: BwrapRuntimeConfig,
    pub network: crate::NetworkRuntimeConfig,
    pub harnesses: HarnessConfigs,
    pub acp: crate::AcpConfig,
    pub config_path: Option<PathBuf>,
}

impl OrchestratorConfig {
    pub fn container(&self) -> &DockerConfig {
        if self.backend == BackendSelection::Podman {
            &self.podman
        } else {
            &self.docker
        }
    }

    pub fn network_capabilities(&self) -> BTreeSet<gatehouse_wire::RuntimeCapability> {
        crate::network::advertised_network_capabilities(self)
    }
}
