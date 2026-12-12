use gatehouse_wire::HarnessKind;

use crate::{BackendSelection, ConfigError, DockerNetwork, OrchestratorConfig};

pub(crate) fn ensure_config(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    ensure_orchestrator(config)?;
    if config.workspace_git_origins.len() > 256
        || config
            .workspace_git_origins
            .iter()
            .any(|origin| gatehouse_wire::workspace_git_origin(origin, true).is_err())
    {
        return Err(ConfigError::field(
            "workspace_git_origins",
            "requires at most 256 exact HTTPS or SSH origins",
        ));
    }
    for (field, path) in [
        ("workspace_git_ca_file", &config.workspace_git_ca_file),
        (
            "workspace_git_ssh_known_hosts_file",
            &config.workspace_git_ssh_known_hosts_file,
        ),
        ("agent_tools_ca_file", &config.agent_tools_ca_file),
    ] {
        if path.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(ConfigError::field(field, "must be an absolute path"));
        }
    }
    if let Some(endpoint) = &config.agent_tools_endpoint {
        let valid_scheme = endpoint.scheme() == "https"
            || (endpoint.scheme() == "http"
                && matches!(endpoint.host_str(), Some("127.0.0.1" | "localhost")));
        if !valid_scheme || endpoint.host_str().is_none() || !endpoint.username().is_empty() {
            return Err(ConfigError::field(
                "agent_tools_endpoint",
                "must be an HTTPS (or loopback HTTP) URL without embedded credentials",
            ));
        }
    }
    if config.shared_storage_roots.len() > 64 {
        return Err(ConfigError::field(
            "shared_storage_roots",
            "allows at most 64 shared storage roots",
        ));
    }
    for (id, root) in &config.shared_storage_roots {
        let valid_id = !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        let valid_root = root.to_str().is_some_and(|text| {
            text.starts_with('/')
                && text.len() <= 4096
                && !text.chars().any(char::is_control)
                && !text.contains('\\')
                && !text.contains("//")
                && text
                    .split('/')
                    .all(|part| part != "." && part != ".." && part != ".gatehouse-workspaces")
        });
        if !valid_id || !valid_root {
            return Err(ConfigError::field(
                "shared_storage_roots",
                "requires ASCII storage IDs mapped to clean absolute paths",
            ));
        }
    }
    ensure_local(config)?;
    ensure_container(&config.docker)?;
    ensure_container(&config.podman)?;
    crate::kubernetes::ensure_kubernetes(
        &config.kubernetes,
        config.backend == BackendSelection::Kubernetes,
    )?;
    crate::libvirt::ensure_libvirt(config)?;
    crate::validation_firecracker::ensure_firecracker(config)?;
    crate::validation_bwrap::ensure_bwrap(config)?;
    crate::network::ensure_network(config)?;
    crate::acp::ensure_acp(config)?;
    ensure_harnesses(config)
}

fn ensure_orchestrator(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    ensure_range(config.max_sessions, 1, 10_000, "max_sessions")?;
    if config.shutdown_grace.is_zero() || config.shutdown_grace > std::time::Duration::from_mins(1)
    {
        return Err(ConfigError::field(
            "shutdown_grace_ms",
            "must be between 1 millisecond and 60 seconds",
        ));
    }
    if config.allowed_workspace_roots.is_empty() {
        return Err(ConfigError::field(
            "allowed_workspace_roots",
            "must contain at least one root",
        ));
    }
    for (field, path) in [
        ("data_dir", &config.data_dir),
        ("session_home_root", &config.session_home_root),
    ] {
        if !path.is_absolute() {
            return Err(ConfigError::field(field, "must be an absolute path"));
        }
    }
    for root in &config.allowed_workspace_roots {
        if !root.is_absolute() {
            return Err(ConfigError::field(
                "allowed_workspace_roots",
                "all roots must be absolute",
            ));
        }
    }
    Ok(())
}

fn ensure_local(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    if !config.local.is_root_allowed
        && (config.local.allowed_uids.contains(&0) || config.local.allowed_gids.contains(&0))
    {
        return Err(ConfigError::field(
            "local.allowed_uids/allowed_gids",
            "root identities and groups require local.allow_root",
        ));
    }
    Ok(())
}

fn ensure_container(container: &crate::DockerConfig) -> Result<(), ConfigError> {
    ensure_text(&container.executable, "container.executable")?;
    if container.memory_bytes == 0
        || container.tmpfs_bytes == 0
        || container.pids == 0
        || !container.cpu_cores.is_finite()
        || container.cpu_cores <= 0.0
    {
        return Err(ConfigError::field(
            "container",
            "resource limits must be finite and greater than zero",
        ));
    }
    if !container.is_root_allowed && (container.uid == 0 || container.gid == 0) {
        return Err(ConfigError::field(
            "container.uid",
            "root container identities require container.allow_root",
        ));
    }
    if let Some(image) = &container.default_image {
        ensure_pinned_image(image, "container.default_image")?;
    }
    if let Some(bin) = &container.firewall_bin {
        let text = bin
            .to_str()
            .ok_or_else(|| ConfigError::field("container.firewall_bin", "must be valid UTF-8"))?;
        ensure_text(text, "container.firewall_bin")?;
    }
    Ok(())
}

fn ensure_harnesses(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    for harness in HarnessKind::ALL {
        let Some(harness_config) = config.harnesses.builtin(harness) else {
            continue;
        };
        ensure_text(&harness_config.executable, "harness.executable")?;
        if let Some(image) = &harness_config.docker_image {
            ensure_pinned_image(image, "harness.image")?;
        }
        if matches!(
            config.backend,
            BackendSelection::Docker | BackendSelection::Podman
        ) && harness_config.is_enabled
            && harness_config
                .docker_image
                .as_ref()
                .or(config.container().default_image.as_ref())
                .is_none()
        {
            return Err(ConfigError::field(
                "harness.image",
                "every enabled Docker harness requires a pinned image",
            ));
        }
        if config.backend == BackendSelection::Kubernetes
            && harness_config.is_enabled
            && harness_config
                .kubernetes_image(&config.kubernetes)
                .is_none()
        {
            return Err(ConfigError::field(
                "harness.image",
                "every enabled Kubernetes harness requires a pinned image",
            ));
        }
    }
    ensure_range(
        config.harnesses.claude.max_line_bytes,
        1_024,
        16_777_216,
        "harness.claude.max_line_bytes",
    )?;
    for (field, timeout) in [
        (
            "harness.opencode.startup_timeout_ms",
            config.harnesses.opencode.startup_timeout,
        ),
        (
            "harness.opencode.request_timeout_ms",
            config.harnesses.opencode.request_timeout,
        ),
    ] {
        if timeout.is_zero() || timeout > std::time::Duration::from_mins(5) {
            return Err(ConfigError::field(
                field,
                "must be between 1 millisecond and 5 minutes",
            ));
        }
    }
    if config.harnesses.opencode.container_port == 0
        || config.harnesses.opencode.max_sse_reconnects == 0
    {
        return Err(ConfigError::field(
            "harness.opencode",
            "container port and SSE reconnects must be greater than zero",
        ));
    }
    if matches!(
        config.backend,
        BackendSelection::Docker | BackendSelection::Podman
    ) && config.harnesses.opencode.harness.is_enabled
        && config.container().network == DockerNetwork::None
    {
        return Err(ConfigError::field(
            "docker.network",
            "OpenCode requires bridge networking for its loopback-published API",
        ));
    }
    if config.backend == BackendSelection::Kubernetes
        && config.harnesses.opencode.harness.is_enabled
        && !config.kubernetes.is_port_forward_enabled
    {
        return Err(ConfigError::field(
            "harness.opencode.enabled",
            "OpenCode requires kubernetes.enable_port_forward = true",
        ));
    }
    Ok(())
}

fn ensure_range(
    value: usize,
    minimum: usize,
    maximum: usize,
    field: &'static str,
) -> Result<(), ConfigError> {
    if !(minimum..=maximum).contains(&value) {
        return Err(ConfigError::field(field, "is outside the supported range"));
    }
    Ok(())
}

fn ensure_text(value: &str, field: &'static str) -> Result<(), ConfigError> {
    if value.trim().is_empty() || value.len() > 4_096 || value.contains('\0') {
        return Err(ConfigError::field(
            field,
            "must be a non-empty command name",
        ));
    }
    Ok(())
}

fn ensure_pinned_image(image: &str, field: &'static str) -> Result<(), ConfigError> {
    if orch_image_ref::ensure_digest_pinned(image).is_err() {
        return Err(ConfigError::field(
            field,
            "must be pinned with a sha256 digest",
        ));
    }
    Ok(())
}
