use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::str::FromStr;

use crate::kubernetes::PartialKubernetesConfig;
use crate::libvirt::PartialLibvirtConfig;
use crate::partial::PartialConfig;
use crate::{ConfigError, Environment};

#[allow(clippy::too_many_lines)]
pub(crate) fn environment_partial(
    environment: &dyn Environment,
) -> Result<PartialConfig, ConfigError> {
    let reader = EnvReader(environment);
    Ok(PartialConfig {
        workspace_git_origins: reader.list("GATEHOUSE_ORCH_WORKSPACE_GIT_ORIGINS")?,
        workspace_git_ca_file: reader.path("GATEHOUSE_ORCH_WORKSPACE_GIT_CA_FILE")?,
        workspace_git_ssh_known_hosts_file: reader
            .path("GATEHOUSE_ORCH_WORKSPACE_GIT_SSH_KNOWN_HOSTS_FILE")?,
        agent_tools_endpoint: reader.string("GATEHOUSE_ORCH_AGENT_TOOLS_ENDPOINT")?,
        agent_tools_ca_file: reader.path("GATEHOUSE_ORCH_AGENT_TOOLS_CA_FILE")?,
        mcp_bridge_executable: reader.path("GATEHOUSE_ORCH_MCP_BRIDGE_EXECUTABLE")?,
        shared_storage_roots: reader
            .list::<String>("GATEHOUSE_ORCH_SHARED_STORAGE_ROOTS")?
            .map(|items| parse_storage_pairs(&items))
            .transpose()?,
        data_dir: reader.path("GATEHOUSE_ORCH_DATA_DIR")?,
        session_home_root: reader.path("GATEHOUSE_ORCH_SESSION_HOME_ROOT")?,
        backend: reader.parse("GATEHOUSE_ORCH_BACKEND")?,
        placement: reader.parse("GATEHOUSE_ORCH_PLACEMENT")?,
        allowed_workspace_roots: reader.paths("GATEHOUSE_ORCH_ALLOWED_WORKSPACE_ROOTS")?,
        max_sessions: reader.parse("GATEHOUSE_ORCH_MAX_SESSIONS")?,
        shutdown_grace_ms: reader.parse("GATEHOUSE_ORCH_SHUTDOWN_GRACE_MS")?,
        local_current_identity: reader.parse("GATEHOUSE_ORCH_LOCAL_CURRENT_IDENTITY")?,
        local_allow_root: reader.parse("GATEHOUSE_ORCH_LOCAL_ALLOW_ROOT")?,
        local_allowed_uids: reader.list("GATEHOUSE_ORCH_LOCAL_ALLOWED_UIDS")?,
        local_allowed_gids: reader.list("GATEHOUSE_ORCH_LOCAL_ALLOWED_GIDS")?,
        docker_identity_mapping: reader.parse("GATEHOUSE_ORCH_DOCKER_IDENTITY_MAPPING")?,
        podman_identity_mapping: reader.parse("GATEHOUSE_ORCH_PODMAN_IDENTITY_MAPPING")?,
        docker_executable: reader.string("GATEHOUSE_ORCH_DOCKER_EXECUTABLE")?,
        podman_executable: reader.string("GATEHOUSE_ORCH_PODMAN_EXECUTABLE")?,
        docker_default_image: reader.string("GATEHOUSE_ORCH_DOCKER_DEFAULT_IMAGE")?,
        podman_default_image: reader.string("GATEHOUSE_ORCH_PODMAN_DEFAULT_IMAGE")?,
        docker_network: reader.parse("GATEHOUSE_ORCH_DOCKER_NETWORK")?,
        podman_network: reader.parse("GATEHOUSE_ORCH_PODMAN_NETWORK")?,
        docker_network_isolation_enabled: reader
            .parse("GATEHOUSE_ORCH_DOCKER_NETWORK_ISOLATION_ENABLED")?,
        podman_network_isolation_enabled: reader
            .parse("GATEHOUSE_ORCH_PODMAN_NETWORK_ISOLATION_ENABLED")?,
        docker_firewall_engine: reader.parse("GATEHOUSE_ORCH_DOCKER_FIREWALL_ENGINE")?,
        podman_firewall_engine: reader.parse("GATEHOUSE_ORCH_PODMAN_FIREWALL_ENGINE")?,
        docker_firewall_bin: reader.path("GATEHOUSE_ORCH_DOCKER_FIREWALL_BIN")?,
        podman_firewall_bin: reader.path("GATEHOUSE_ORCH_PODMAN_FIREWALL_BIN")?,
        docker_memory_bytes: reader.parse("GATEHOUSE_ORCH_DOCKER_MEMORY_BYTES")?,
        podman_memory_bytes: reader.parse("GATEHOUSE_ORCH_PODMAN_MEMORY_BYTES")?,
        docker_cpu_cores: reader.parse("GATEHOUSE_ORCH_DOCKER_CPU_CORES")?,
        podman_cpu_cores: reader.parse("GATEHOUSE_ORCH_PODMAN_CPU_CORES")?,
        docker_pids: reader.parse("GATEHOUSE_ORCH_DOCKER_PIDS")?,
        podman_pids: reader.parse("GATEHOUSE_ORCH_PODMAN_PIDS")?,
        docker_tmpfs_bytes: reader.parse("GATEHOUSE_ORCH_DOCKER_TMPFS_BYTES")?,
        podman_tmpfs_bytes: reader.parse("GATEHOUSE_ORCH_PODMAN_TMPFS_BYTES")?,
        docker_uid: reader.parse("GATEHOUSE_ORCH_DOCKER_UID")?,
        podman_uid: reader.parse("GATEHOUSE_ORCH_PODMAN_UID")?,
        docker_gid: reader.parse("GATEHOUSE_ORCH_DOCKER_GID")?,
        podman_gid: reader.parse("GATEHOUSE_ORCH_PODMAN_GID")?,
        docker_allow_root: reader.parse("GATEHOUSE_ORCH_DOCKER_ALLOW_ROOT")?,
        podman_allow_root: reader.parse("GATEHOUSE_ORCH_PODMAN_ALLOW_ROOT")?,
        kubernetes: PartialKubernetesConfig {
            api_url: reader.string("GATEHOUSE_ORCH_KUBERNETES_API_URL")?,
            namespace: reader.string("GATEHOUSE_ORCH_KUBERNETES_NAMESPACE")?,
            token_file: reader.path("GATEHOUSE_ORCH_KUBERNETES_TOKEN_FILE")?,
            ca_file: reader.path("GATEHOUSE_ORCH_KUBERNETES_CA_FILE")?,
            default_image: reader.string("GATEHOUSE_ORCH_KUBERNETES_DEFAULT_IMAGE")?,
            memory_bytes: reader.parse("GATEHOUSE_ORCH_KUBERNETES_MEMORY_BYTES")?,
            cpu_cores: reader.parse("GATEHOUSE_ORCH_KUBERNETES_CPU_CORES")?,
            ephemeral_storage_bytes: reader
                .parse("GATEHOUSE_ORCH_KUBERNETES_EPHEMERAL_STORAGE_BYTES")?,
            tmpfs_bytes: reader.parse("GATEHOUSE_ORCH_KUBERNETES_TMPFS_BYTES")?,
            uid: reader.parse("GATEHOUSE_ORCH_KUBERNETES_UID")?,
            gid: reader.parse("GATEHOUSE_ORCH_KUBERNETES_GID")?,
            runtime_class_name: reader.string("GATEHOUSE_ORCH_KUBERNETES_RUNTIME_CLASS_NAME")?,
            service_account_name: reader
                .string("GATEHOUSE_ORCH_KUBERNETES_SERVICE_ACCOUNT_NAME")?,
            dns_policy: reader.parse("GATEHOUSE_ORCH_KUBERNETES_DNS_POLICY")?,
            dns_nameservers: reader.list("GATEHOUSE_ORCH_KUBERNETES_DNS_NAMESERVERS")?,
            dns_searches: reader.list("GATEHOUSE_ORCH_KUBERNETES_DNS_SEARCHES")?,
            image_pull_secrets: reader.list("GATEHOUSE_ORCH_KUBERNETES_IMAGE_PULL_SECRETS")?,
            active_deadline_seconds: reader
                .parse("GATEHOUSE_ORCH_KUBERNETES_ACTIVE_DEADLINE_SECONDS")?,
            termination_grace_seconds: reader
                .parse("GATEHOUSE_ORCH_KUBERNETES_TERMINATION_GRACE_SECONDS")?,
            network_policy_enforcement: reader
                .parse("GATEHOUSE_ORCH_KUBERNETES_NETWORK_POLICY_ENFORCEMENT")?,
            network_policy_allow_cluster_dns: reader
                .parse("GATEHOUSE_ORCH_KUBERNETES_NETWORK_POLICY_ALLOW_CLUSTER_DNS")?,
            enable_exec_pty: reader.parse("GATEHOUSE_ORCH_KUBERNETES_ENABLE_EXEC_PTY")?,
            enable_port_forward: reader.parse("GATEHOUSE_ORCH_KUBERNETES_ENABLE_PORT_FORWARD")?,
            workspace_secret_max_bytes: reader
                .parse("GATEHOUSE_ORCH_KUBERNETES_WORKSPACE_SECRET_MAX_BYTES")?,
        },
        libvirt: PartialLibvirtConfig::from_env(&reader)?,
        antigravity_enabled: reader.parse("GATEHOUSE_ORCH_ANTIGRAVITY_ENABLED")?,
        codex_enabled: reader.parse("GATEHOUSE_ORCH_CODEX_ENABLED")?,
        antigravity_executable: reader.string("GATEHOUSE_ORCH_ANTIGRAVITY_EXECUTABLE")?,
        codex_executable: reader.string("GATEHOUSE_ORCH_CODEX_EXECUTABLE")?,
        antigravity_image: reader.string("GATEHOUSE_ORCH_ANTIGRAVITY_IMAGE")?,
        codex_image: reader.string("GATEHOUSE_ORCH_CODEX_IMAGE")?,
        claude_enabled: reader.parse("GATEHOUSE_ORCH_CLAUDE_ENABLED")?,
        claude_executable: reader.string("GATEHOUSE_ORCH_CLAUDE_EXECUTABLE")?,
        claude_image: reader.string("GATEHOUSE_ORCH_CLAUDE_IMAGE")?,
        claude_max_line_bytes: reader.parse("GATEHOUSE_ORCH_CLAUDE_MAX_LINE_BYTES")?,
        opencode_enabled: reader.parse("GATEHOUSE_ORCH_OPENCODE_ENABLED")?,
        opencode_executable: reader.string("GATEHOUSE_ORCH_OPENCODE_EXECUTABLE")?,
        opencode_image: reader.string("GATEHOUSE_ORCH_OPENCODE_IMAGE")?,
        opencode_startup_timeout_ms: reader.parse("GATEHOUSE_ORCH_OPENCODE_STARTUP_TIMEOUT_MS")?,
        opencode_request_timeout_ms: reader.parse("GATEHOUSE_ORCH_OPENCODE_REQUEST_TIMEOUT_MS")?,
        opencode_container_port: reader.parse("GATEHOUSE_ORCH_OPENCODE_CONTAINER_PORT")?,
        opencode_max_sse_reconnects: reader.parse("GATEHOUSE_ORCH_OPENCODE_MAX_SSE_RECONNECTS")?,
        firecracker: crate::partial_firecracker::from_env(&|name| reader.string(name), &|name| {
            reader.path(name)
        })?,
        bwrap: crate::partial_bwrap::PartialBwrapConfig::from_env(&reader)?,
        network: crate::network::PartialNetworkConfig::from_env(&reader)?,
        acp: crate::acp::PartialAcpSection::default(),
    })
}

pub(crate) struct EnvReader<'a>(&'a dyn Environment);

impl EnvReader<'_> {
    fn value(&self, name: &'static str) -> Result<Option<String>, ConfigError> {
        let Some(value) = self.0.get(name).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        value
            .into_string()
            .map(Some)
            .map_err(|_: OsString| ConfigError::variable(name, "must be valid UTF-8"))
    }

    pub(crate) fn string(&self, name: &'static str) -> Result<Option<String>, ConfigError> {
        self.value(name)
    }

    pub(crate) fn path(&self, name: &'static str) -> Result<Option<PathBuf>, ConfigError> {
        self.value(name).map(|value| value.map(PathBuf::from))
    }

    pub(crate) fn parse<T>(&self, name: &'static str) -> Result<Option<T>, ConfigError>
    where
        T: FromStr,
    {
        self.value(name)?
            .map(|value| {
                value
                    .parse()
                    .map_err(|_| ConfigError::variable(name, "has an invalid value"))
            })
            .transpose()
    }

    pub(crate) fn list<T>(&self, name: &'static str) -> Result<Option<Vec<T>>, ConfigError>
    where
        T: FromStr,
    {
        self.value(name)?
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(|part| {
                        part.parse()
                            .map_err(|_| ConfigError::variable(name, "contains an invalid item"))
                    })
                    .collect()
            })
            .transpose()
    }

    pub(crate) fn paths(&self, name: &'static str) -> Result<Option<Vec<PathBuf>>, ConfigError> {
        let Some(value) = self.0.get(name).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let paths: Vec<_> = std::env::split_paths(&value).collect();
        if paths.is_empty() {
            return Err(ConfigError::variable(
                name,
                "must contain at least one path",
            ));
        }
        Ok(Some(paths))
    }
}

pub(crate) fn parse_storage_pairs(
    items: &[String],
) -> Result<BTreeMap<String, PathBuf>, ConfigError> {
    let mut map = BTreeMap::new();
    for item in items {
        let Some((id, path)) = item.split_once('=') else {
            return Err(ConfigError::field(
                "shared_storage_roots",
                "entries must use storage_id=/absolute/path format",
            ));
        };
        let id = id.trim();
        let path = path.trim();
        if id.is_empty() || path.is_empty() || map.contains_key(id) {
            return Err(ConfigError::field(
                "shared_storage_roots",
                "entries must have unique non-empty storage IDs and paths",
            ));
        }
        map.insert(id.to_owned(), PathBuf::from(path));
    }
    Ok(map)
}
