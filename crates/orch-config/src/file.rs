use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::acp::PartialAcpSection;
use crate::kubernetes::{KubernetesSection, PartialKubernetesConfig};
use crate::libvirt::PartialLibvirtConfig;
use crate::network::PartialNetworkConfig;
use crate::partial::PartialConfig;
use crate::partial_bwrap::PartialBwrapConfig;
use crate::partial_firecracker::FirecrackerPartial;
use crate::{BackendSelection, ConfigError, DockerNetwork, PlacementSelection};

const MAX_CONFIG_BYTES: u64 = 1_048_576;

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    orchestrator: OrchestratorSection,
    local: LocalSection,
    docker: DockerSection,
    podman: DockerSection,
    kubernetes: KubernetesSection,
    libvirt: PartialLibvirtConfig,
    firecracker: FirecrackerPartial,
    bwrap: PartialBwrapConfig,
    network: PartialNetworkConfig,
    harness: HarnessSections,
    acp: PartialAcpSection,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct OrchestratorSection {
    data_dir: Option<PathBuf>,
    session_home_root: Option<PathBuf>,
    backend: Option<BackendSelection>,
    placement: Option<PlacementSelection>,
    allowed_workspace_roots: Option<Vec<PathBuf>>,
    shared_storage_roots: Option<BTreeMap<String, PathBuf>>,
    workspace_git_origins: Option<Vec<String>>,
    workspace_git_ca_file: Option<PathBuf>,
    workspace_git_ssh_known_hosts_file: Option<PathBuf>,
    agent_tools_endpoint: Option<String>,
    agent_tools_ca_file: Option<PathBuf>,
    mcp_bridge_executable: Option<PathBuf>,
    max_sessions: Option<usize>,
    shutdown_grace_ms: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct LocalSection {
    current_identity: Option<bool>,
    allow_root: Option<bool>,
    allowed_uids: Option<Vec<u32>>,
    allowed_gids: Option<Vec<u32>>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct DockerSection {
    identity_mapping: Option<crate::ContainerIdentityMapping>,
    executable: Option<String>,
    default_image: Option<String>,
    network: Option<DockerNetwork>,
    network_isolation_enabled: Option<bool>,
    firewall_engine: Option<crate::FirewallEngine>,
    firewall_bin: Option<PathBuf>,
    memory_bytes: Option<u64>,
    cpu_cores: Option<f64>,
    pids: Option<u32>,
    tmpfs_bytes: Option<u64>,
    uid: Option<u32>,
    gid: Option<u32>,
    allow_root: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct HarnessSections {
    antigravity: HarnessSection,
    codex: HarnessSection,
    claude: ClaudeHarnessSection,
    opencode: OpenCodeHarnessSection,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct HarnessSection {
    enabled: Option<bool>,
    executable: Option<String>,
    image: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ClaudeHarnessSection {
    enabled: Option<bool>,
    executable: Option<String>,
    image: Option<String>,
    max_line_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct OpenCodeHarnessSection {
    enabled: Option<bool>,
    executable: Option<String>,
    image: Option<String>,
    startup_timeout_ms: Option<u64>,
    request_timeout_ms: Option<u64>,
    container_port: Option<u16>,
    max_sse_reconnects: Option<u8>,
}

pub(crate) fn load_file(path: &Path) -> Result<PartialConfig, ConfigError> {
    if !path.is_file() {
        return Err(ConfigError::FileNotFound(path.to_path_buf()));
    }
    let file = fs::File::open(path).map_err(|source| ConfigError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|source| ConfigError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
    parse_file(&text, path)
}

pub(crate) fn parse_file(text: &str, path: &Path) -> Result<PartialConfig, ConfigError> {
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::FileTooLarge {
            path: path.to_path_buf(),
            limit: MAX_CONFIG_BYTES,
        });
    }
    let file: ConfigFile = toml::from_str(text).map_err(|error| ConfigError::ParseFile {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let mut partial = PartialConfig {
        data_dir: file.orchestrator.data_dir,
        session_home_root: file.orchestrator.session_home_root,
        backend: file.orchestrator.backend,
        placement: file.orchestrator.placement,
        allowed_workspace_roots: file.orchestrator.allowed_workspace_roots,
        shared_storage_roots: file.orchestrator.shared_storage_roots,
        workspace_git_origins: file.orchestrator.workspace_git_origins,
        workspace_git_ca_file: file.orchestrator.workspace_git_ca_file,
        workspace_git_ssh_known_hosts_file: file.orchestrator.workspace_git_ssh_known_hosts_file,
        agent_tools_endpoint: file.orchestrator.agent_tools_endpoint,
        agent_tools_ca_file: file.orchestrator.agent_tools_ca_file,
        mcp_bridge_executable: file.orchestrator.mcp_bridge_executable,
        max_sessions: file.orchestrator.max_sessions,
        shutdown_grace_ms: file.orchestrator.shutdown_grace_ms,
        local_current_identity: file.local.current_identity,
        local_allow_root: file.local.allow_root,
        local_allowed_uids: file.local.allowed_uids,
        local_allowed_gids: file.local.allowed_gids,
        docker_identity_mapping: file.docker.identity_mapping,
        podman_identity_mapping: file.podman.identity_mapping,
        docker_executable: file.docker.executable,
        podman_executable: file.podman.executable,
        docker_default_image: file.docker.default_image,
        podman_default_image: file.podman.default_image,
        docker_network: file.docker.network,
        podman_network: file.podman.network,
        docker_network_isolation_enabled: file.docker.network_isolation_enabled,
        podman_network_isolation_enabled: file.podman.network_isolation_enabled,
        docker_firewall_engine: file.docker.firewall_engine,
        podman_firewall_engine: file.podman.firewall_engine,
        docker_firewall_bin: file.docker.firewall_bin,
        podman_firewall_bin: file.podman.firewall_bin,
        docker_memory_bytes: file.docker.memory_bytes,
        podman_memory_bytes: file.podman.memory_bytes,
        docker_cpu_cores: file.docker.cpu_cores,
        podman_cpu_cores: file.podman.cpu_cores,
        docker_pids: file.docker.pids,
        podman_pids: file.podman.pids,
        docker_tmpfs_bytes: file.docker.tmpfs_bytes,
        podman_tmpfs_bytes: file.podman.tmpfs_bytes,
        docker_uid: file.docker.uid,
        podman_uid: file.podman.uid,
        docker_gid: file.docker.gid,
        podman_gid: file.podman.gid,
        docker_allow_root: file.docker.allow_root,
        podman_allow_root: file.podman.allow_root,
        kubernetes: PartialKubernetesConfig::from_section(file.kubernetes),
        libvirt: file.libvirt,
        antigravity_enabled: file.harness.antigravity.enabled,
        codex_enabled: file.harness.codex.enabled,
        antigravity_executable: file.harness.antigravity.executable,
        codex_executable: file.harness.codex.executable,
        antigravity_image: file.harness.antigravity.image,
        codex_image: file.harness.codex.image,
        claude_enabled: file.harness.claude.enabled,
        claude_executable: file.harness.claude.executable,
        claude_image: file.harness.claude.image,
        claude_max_line_bytes: file.harness.claude.max_line_bytes,
        opencode_enabled: file.harness.opencode.enabled,
        opencode_executable: file.harness.opencode.executable,
        opencode_image: file.harness.opencode.image,
        opencode_startup_timeout_ms: file.harness.opencode.startup_timeout_ms,
        opencode_request_timeout_ms: file.harness.opencode.request_timeout_ms,
        opencode_container_port: file.harness.opencode.container_port,
        opencode_max_sse_reconnects: file.harness.opencode.max_sse_reconnects,
        firecracker: file.firecracker,
        bwrap: file.bwrap,
        network: file.network,
        acp: file.acp,
    };
    partial.absolutize_paths(path.parent().unwrap_or_else(|| Path::new(".")));
    Ok(partial)
}
