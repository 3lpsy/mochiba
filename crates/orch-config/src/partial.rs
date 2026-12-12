use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::acp::PartialAcpSection;
use crate::kubernetes::PartialKubernetesConfig;
use crate::libvirt::PartialLibvirtConfig;
use crate::network::PartialNetworkConfig;
use crate::partial_bwrap::PartialBwrapConfig;
use crate::partial_firecracker::{FirecrackerPartial, normalize_absolute};
use crate::{BackendSelection, ConfigArgs, ConfigError, DockerNetwork, PlacementSelection};

#[derive(Debug, Clone, Default)]
pub(crate) struct PartialConfig {
    pub data_dir: Option<PathBuf>,
    pub session_home_root: Option<PathBuf>,
    pub backend: Option<BackendSelection>,
    pub placement: Option<PlacementSelection>,
    pub allowed_workspace_roots: Option<Vec<PathBuf>>,
    pub shared_storage_roots: Option<BTreeMap<String, PathBuf>>,
    pub workspace_git_origins: Option<Vec<String>>,
    pub workspace_git_ca_file: Option<PathBuf>,
    pub workspace_git_ssh_known_hosts_file: Option<PathBuf>,
    pub agent_tools_endpoint: Option<String>,
    pub agent_tools_ca_file: Option<PathBuf>,
    pub mcp_bridge_executable: Option<PathBuf>,
    pub max_sessions: Option<usize>,
    pub shutdown_grace_ms: Option<u64>,
    pub local_current_identity: Option<bool>,
    pub local_allow_root: Option<bool>,
    pub local_allowed_uids: Option<Vec<u32>>,
    pub local_allowed_gids: Option<Vec<u32>>,
    pub docker_identity_mapping: Option<crate::ContainerIdentityMapping>,
    pub podman_identity_mapping: Option<crate::ContainerIdentityMapping>,
    pub docker_executable: Option<String>,
    pub podman_executable: Option<String>,
    pub docker_default_image: Option<String>,
    pub podman_default_image: Option<String>,
    pub docker_network: Option<DockerNetwork>,
    pub podman_network: Option<DockerNetwork>,
    pub docker_network_isolation_enabled: Option<bool>,
    pub podman_network_isolation_enabled: Option<bool>,
    pub docker_firewall_engine: Option<crate::FirewallEngine>,
    pub podman_firewall_engine: Option<crate::FirewallEngine>,
    pub docker_firewall_bin: Option<PathBuf>,
    pub podman_firewall_bin: Option<PathBuf>,
    pub docker_memory_bytes: Option<u64>,
    pub podman_memory_bytes: Option<u64>,
    pub docker_cpu_cores: Option<f64>,
    pub podman_cpu_cores: Option<f64>,
    pub docker_pids: Option<u32>,
    pub podman_pids: Option<u32>,
    pub docker_tmpfs_bytes: Option<u64>,
    pub podman_tmpfs_bytes: Option<u64>,
    pub docker_uid: Option<u32>,
    pub podman_uid: Option<u32>,
    pub docker_gid: Option<u32>,
    pub podman_gid: Option<u32>,
    pub docker_allow_root: Option<bool>,
    pub podman_allow_root: Option<bool>,
    pub kubernetes: PartialKubernetesConfig,
    pub libvirt: PartialLibvirtConfig,
    pub antigravity_enabled: Option<bool>,
    pub codex_enabled: Option<bool>,
    pub antigravity_executable: Option<String>,
    pub codex_executable: Option<String>,
    pub antigravity_image: Option<String>,
    pub codex_image: Option<String>,
    pub claude_enabled: Option<bool>,
    pub claude_executable: Option<String>,
    pub claude_image: Option<String>,
    pub claude_max_line_bytes: Option<usize>,
    pub opencode_enabled: Option<bool>,
    pub opencode_executable: Option<String>,
    pub opencode_image: Option<String>,
    pub opencode_startup_timeout_ms: Option<u64>,
    pub opencode_request_timeout_ms: Option<u64>,
    pub opencode_container_port: Option<u16>,
    pub opencode_max_sse_reconnects: Option<u8>,
    pub firecracker: FirecrackerPartial,
    pub bwrap: PartialBwrapConfig,
    pub network: PartialNetworkConfig,
    pub acp: PartialAcpSection,
}

impl PartialConfig {
    pub fn merge(&mut self, higher: Self) {
        macro_rules! replace {
            ($($field:ident),+ $(,)?) => {
                $(if higher.$field.is_some() { self.$field = higher.$field; })+
            };
        }
        replace!(
            data_dir,
            session_home_root,
            backend,
            placement,
            allowed_workspace_roots,
            shared_storage_roots,
            workspace_git_origins,
            workspace_git_ca_file,
            workspace_git_ssh_known_hosts_file,
            agent_tools_endpoint,
            agent_tools_ca_file,
            mcp_bridge_executable,
            max_sessions,
            shutdown_grace_ms,
            local_current_identity,
            local_allow_root,
            local_allowed_uids,
            local_allowed_gids,
            docker_identity_mapping,
            podman_identity_mapping,
            docker_executable,
            podman_executable,
            docker_default_image,
            podman_default_image,
            docker_network,
            podman_network,
            docker_network_isolation_enabled,
            podman_network_isolation_enabled,
            docker_firewall_engine,
            podman_firewall_engine,
            docker_firewall_bin,
            podman_firewall_bin,
            docker_memory_bytes,
            podman_memory_bytes,
            docker_cpu_cores,
            podman_cpu_cores,
            docker_pids,
            podman_pids,
            docker_tmpfs_bytes,
            podman_tmpfs_bytes,
            docker_uid,
            podman_uid,
            docker_gid,
            podman_gid,
            docker_allow_root,
            podman_allow_root,
            antigravity_enabled,
            codex_enabled,
            antigravity_executable,
            codex_executable,
            antigravity_image,
            codex_image,
            claude_enabled,
            claude_executable,
            claude_image,
            claude_max_line_bytes,
            opencode_enabled,
            opencode_executable,
            opencode_image,
            opencode_startup_timeout_ms,
            opencode_request_timeout_ms,
            opencode_container_port,
            opencode_max_sse_reconnects,
        );
        self.kubernetes.merge(higher.kubernetes);
        self.libvirt.merge(higher.libvirt);
        self.firecracker.merge(higher.firecracker);
        self.bwrap.merge(higher.bwrap);
        self.network.merge(higher.network);
        self.acp.merge(higher.acp);
    }

    pub fn absolutize_paths(&mut self, base: &Path) {
        for path in [
            &mut self.data_dir,
            &mut self.session_home_root,
            &mut self.workspace_git_ca_file,
            &mut self.workspace_git_ssh_known_hosts_file,
            &mut self.agent_tools_ca_file,
        ]
        .into_iter()
        .flatten()
        {
            *path = normalize_absolute(base, path);
        }
        if let Some(paths) = &mut self.allowed_workspace_roots {
            for path in paths {
                *path = normalize_absolute(base, path);
            }
        }
        if let Some(roots) = &mut self.shared_storage_roots {
            for path in roots.values_mut() {
                *path = normalize_absolute(base, path);
            }
        }
        self.kubernetes.absolutize_paths(base);
        self.libvirt.absolutize_paths(base);
        self.firecracker.absolutize_paths(base);
        self.bwrap.absolutize_paths(base);
        self.network.absolutize_paths(base);
    }

    pub fn from_args(args: &ConfigArgs) -> Result<Self, ConfigError> {
        let shared_storage_roots = args
            .shared_storage_roots
            .as_ref()
            .map(|items| crate::env_parse::parse_storage_pairs(items))
            .transpose()?;
        Ok(Self {
            data_dir: args.data_dir.clone(),
            session_home_root: args.session_home_root.clone(),
            backend: args.backend,
            placement: args.placement,
            allowed_workspace_roots: args.allowed_workspace_roots.clone(),
            shared_storage_roots,
            workspace_git_origins: args.workspace_git_origins.clone(),
            workspace_git_ca_file: args.workspace_git_ca_file.clone(),
            workspace_git_ssh_known_hosts_file: args.workspace_git_ssh_known_hosts_file.clone(),
            agent_tools_endpoint: args.agent_tools_endpoint.clone(),
            agent_tools_ca_file: args.agent_tools_ca_file.clone(),
            mcp_bridge_executable: args.mcp_bridge_executable.clone(),
            max_sessions: args.max_sessions,
            shutdown_grace_ms: args.shutdown_grace_ms,
            local_current_identity: args.local_current_identity,
            local_allow_root: args.local_allow_root,
            local_allowed_uids: args.local_allowed_uids.clone(),
            local_allowed_gids: args.local_allowed_gids.clone(),
            docker_identity_mapping: args.docker_identity_mapping,
            podman_identity_mapping: args.podman_identity_mapping,
            docker_executable: args.docker_executable.clone(),
            podman_executable: args.podman_executable.clone(),
            docker_default_image: args.docker_default_image.clone(),
            podman_default_image: args.podman_default_image.clone(),
            docker_network: args.docker_network,
            podman_network: args.podman_network,
            docker_network_isolation_enabled: None,
            podman_network_isolation_enabled: None,
            docker_firewall_engine: None,
            podman_firewall_engine: None,
            docker_firewall_bin: None,
            podman_firewall_bin: None,
            docker_memory_bytes: args.docker_memory_bytes,
            podman_memory_bytes: args.podman_memory_bytes,
            docker_cpu_cores: args.docker_cpu_cores,
            podman_cpu_cores: args.podman_cpu_cores,
            docker_pids: args.docker_pids,
            podman_pids: args.podman_pids,
            docker_tmpfs_bytes: args.docker_tmpfs_bytes,
            podman_tmpfs_bytes: args.podman_tmpfs_bytes,
            docker_uid: args.docker_uid,
            podman_uid: args.podman_uid,
            docker_gid: args.docker_gid,
            podman_gid: args.podman_gid,
            docker_allow_root: args.docker_allow_root,
            podman_allow_root: args.podman_allow_root,
            kubernetes: PartialKubernetesConfig::from_args(args),
            libvirt: PartialLibvirtConfig::from_args(args),
            antigravity_enabled: args.antigravity_enabled,
            codex_enabled: args.codex_enabled,
            antigravity_executable: args.antigravity_executable.clone(),
            codex_executable: args.codex_executable.clone(),
            antigravity_image: args.antigravity_image.clone(),
            codex_image: args.codex_image.clone(),
            claude_enabled: args.claude_enabled,
            claude_executable: args.claude_executable.clone(),
            claude_image: args.claude_image.clone(),
            claude_max_line_bytes: args.claude_max_line_bytes,
            opencode_enabled: args.opencode_enabled,
            opencode_executable: args.opencode_executable.clone(),
            opencode_image: args.opencode_image.clone(),
            opencode_startup_timeout_ms: args.opencode_startup_timeout_ms,
            opencode_request_timeout_ms: args.opencode_request_timeout_ms,
            opencode_container_port: args.opencode_container_port,
            opencode_max_sse_reconnects: args.opencode_max_sse_reconnects,
            firecracker: FirecrackerPartial::from_args(args),
            bwrap: PartialBwrapConfig::from_args(args),
            network: PartialNetworkConfig {
                service_tunnels: args.network_service_tunnels,
                reserved_loopback_ports: args.network_reserved_loopback_ports.clone(),
                ..PartialNetworkConfig::default()
            },
            acp: PartialAcpSection::default(),
        })
    }
}
