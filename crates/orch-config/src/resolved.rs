use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::env_parse::environment_partial;
use crate::environment::SystemEnvironment;
use crate::file::load_file;
use crate::partial::PartialConfig;
use crate::validation::ensure_config;
use crate::{
    BackendSelection, ClaudeHarnessConfig, ConfigArgs, ConfigError, DockerConfig, DockerNetwork,
    Environment, HarnessConfig, HarnessConfigs, LocalConfig, OpenCodeHarnessConfig,
    OrchestratorConfig,
};

impl OrchestratorConfig {
    /// Parse and validate a remote worker's configuration using only defaults and its own file.
    pub fn parse_template(text: &str) -> Result<Self, ConfigError> {
        let path = Path::new("/var/lib/mochiba/worker.toml");
        let partial = crate::file::parse_file(text, path)?;
        let config = from_partial(
            partial,
            Path::new("/var/lib/mochiba"),
            Some(path.to_owned()),
        )?;
        ensure_config(&config)?;
        Ok(config)
    }

    /// Check a remote worker's configuration with only the defaults and its own file.
    pub fn validate_template(text: &str) -> Result<(), ConfigError> {
        Self::parse_template(text).map(|_| ())
    }

    pub fn resolve(args: &ConfigArgs) -> Result<Self, ConfigError> {
        let current_dir = std::env::current_dir().map_err(ConfigError::CurrentDirectory)?;
        Self::resolve_with(args, &SystemEnvironment, &current_dir)
    }

    pub fn resolve_with(
        args: &ConfigArgs,
        environment: &dyn Environment,
        current_dir: &Path,
    ) -> Result<Self, ConfigError> {
        let config_path = args.config.clone().or_else(|| {
            environment
                .get("GATEHOUSE_ORCH_CONFIG")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        let config_path = config_path.map(|path| absolute(current_dir, &path));
        let mut partial = if let Some(path) = &config_path {
            load_file(path)?
        } else {
            PartialConfig::default()
        };
        let mut env = environment_partial(environment)?;
        env.absolutize_paths(current_dir);
        partial.merge(env);
        let mut cli = PartialConfig::from_args(args)?;
        cli.absolutize_paths(current_dir);
        partial.merge(cli);
        let config = from_partial(partial, current_dir, config_path)?;
        ensure_config(&config)?;
        Ok(config)
    }
}

fn parse_agent_tools_endpoint(raw: Option<&str>) -> Result<Option<url::Url>, ConfigError> {
    raw.map(|value| {
        url::Url::parse(value).map_err(|_| {
            ConfigError::field(
                "agent_tools_endpoint",
                "must be a valid HTTPS (or loopback HTTP) URL",
            )
        })
    })
    .transpose()
}

fn from_partial(
    partial: PartialConfig,
    current_dir: &Path,
    config_path: Option<PathBuf>,
) -> Result<OrchestratorConfig, ConfigError> {
    let docker = container_config(&partial, false);
    let podman = container_config(&partial, true);
    let data_dir = partial
        .data_dir
        .unwrap_or_else(|| current_dir.join("data/orchestrator"));
    let libvirt = partial.libvirt.resolve(&data_dir);
    let firecracker = partial.firecracker.resolve(&data_dir);
    let bwrap = partial.bwrap.resolve(&data_dir);
    let session_home_root = partial
        .session_home_root
        .unwrap_or_else(|| data_dir.join("sessions"));
    let agent_tools_endpoint = parse_agent_tools_endpoint(partial.agent_tools_endpoint.as_deref())?;
    Ok(OrchestratorConfig {
        shared_storage_roots: partial.shared_storage_roots.unwrap_or_default(),
        workspace_git_origins: partial.workspace_git_origins.unwrap_or_default(),
        workspace_git_ca_file: partial.workspace_git_ca_file,
        workspace_git_ssh_known_hosts_file: partial.workspace_git_ssh_known_hosts_file,
        agent_tools_endpoint,
        agent_tools_ca_file: partial.agent_tools_ca_file,
        mcp_bridge_executable: partial.mcp_bridge_executable,
        data_dir,
        session_home_root,
        backend: partial.backend.unwrap_or(BackendSelection::Local),
        placement: partial.placement,
        allowed_workspace_roots: partial
            .allowed_workspace_roots
            .unwrap_or_else(|| vec![current_dir.to_path_buf()]),
        max_sessions: partial.max_sessions.unwrap_or(8),
        shutdown_grace: Duration::from_millis(partial.shutdown_grace_ms.unwrap_or(10_000)),
        local: LocalConfig {
            is_current_identity_allowed: partial.local_current_identity.unwrap_or(true),
            is_root_allowed: partial.local_allow_root.unwrap_or(false),
            allowed_uids: partial
                .local_allowed_uids
                .unwrap_or_default()
                .into_iter()
                .collect(),
            allowed_gids: partial
                .local_allowed_gids
                .unwrap_or_default()
                .into_iter()
                .collect(),
        },
        docker,
        podman,
        kubernetes: partial.kubernetes.resolve(),
        libvirt,
        firecracker,
        bwrap,
        network: partial.network.resolve(),
        harnesses: HarnessConfigs {
            antigravity: HarnessConfig {
                is_enabled: partial.antigravity_enabled.unwrap_or(false),
                executable: partial
                    .antigravity_executable
                    .unwrap_or_else(|| "agy".into()),
                docker_image: partial.antigravity_image,
            },
            codex: HarnessConfig {
                is_enabled: partial.codex_enabled.unwrap_or(true),
                executable: partial
                    .codex_executable
                    .unwrap_or_else(|| "codex".to_owned()),
                docker_image: partial.codex_image,
            },
            claude: ClaudeHarnessConfig {
                harness: HarnessConfig {
                    is_enabled: partial.claude_enabled.unwrap_or(true),
                    executable: partial
                        .claude_executable
                        .unwrap_or_else(|| "claude".to_owned()),
                    docker_image: partial.claude_image,
                },
                max_line_bytes: partial.claude_max_line_bytes.unwrap_or(1_048_576),
            },
            opencode: OpenCodeHarnessConfig {
                harness: HarnessConfig {
                    is_enabled: partial.opencode_enabled.unwrap_or(true),
                    executable: partial
                        .opencode_executable
                        .unwrap_or_else(|| "opencode".to_owned()),
                    docker_image: partial.opencode_image,
                },
                startup_timeout: Duration::from_millis(
                    partial.opencode_startup_timeout_ms.unwrap_or(15_000),
                ),
                request_timeout: Duration::from_millis(
                    partial.opencode_request_timeout_ms.unwrap_or(15_000),
                ),
                container_port: partial.opencode_container_port.unwrap_or(4_096),
                max_sse_reconnects: partial.opencode_max_sse_reconnects.unwrap_or(3),
            },
        },
        acp: partial.acp.resolve(),
        config_path,
    })
}

fn absolute(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn container_config(partial: &PartialConfig, is_podman: bool) -> DockerConfig {
    macro_rules! select {
        ($docker:ident, $podman:ident) => {
            if is_podman {
                &partial.$podman
            } else {
                &partial.$docker
            }
        };
    }
    DockerConfig {
        identity_mapping: select!(docker_identity_mapping, podman_identity_mapping)
            .unwrap_or(crate::ContainerIdentityMapping::Host),
        executable: select!(docker_executable, podman_executable)
            .clone()
            .unwrap_or_else(|| if is_podman { "podman" } else { "docker" }.into()),
        default_image: select!(docker_default_image, podman_default_image).clone(),
        network: select!(docker_network, podman_network).unwrap_or(DockerNetwork::None),
        is_network_isolation_enabled: select!(
            docker_network_isolation_enabled,
            podman_network_isolation_enabled
        )
        .unwrap_or(false),
        firewall_engine: select!(docker_firewall_engine, podman_firewall_engine)
            .unwrap_or_default(),
        firewall_bin: select!(docker_firewall_bin, podman_firewall_bin).clone(),
        memory_bytes: select!(docker_memory_bytes, podman_memory_bytes)
            .unwrap_or(4 * 1024 * 1024 * 1024),
        cpu_cores: select!(docker_cpu_cores, podman_cpu_cores).unwrap_or(2.0),
        pids: select!(docker_pids, podman_pids).unwrap_or(512),
        tmpfs_bytes: select!(docker_tmpfs_bytes, podman_tmpfs_bytes).unwrap_or(64 * 1_048_576),
        uid: select!(docker_uid, podman_uid).unwrap_or(10_001),
        gid: select!(docker_gid, podman_gid).unwrap_or(10_001),
        is_root_allowed: select!(docker_allow_root, podman_allow_root).unwrap_or(false),
    }
}
