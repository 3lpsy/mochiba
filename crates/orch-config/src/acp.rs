use std::collections::BTreeMap;
use std::time::Duration;

use gatehouse_wire::{AcpAgentDescriptor, MAX_ACP_AGENTS, is_valid_acp_agent_id};
use serde::Deserialize;

use crate::{
    BackendSelection, ConfigError, DockerConfig, FirecrackerRuntimeConfig, LibvirtImageSource,
    LibvirtRuntimeConfig, OrchestratorConfig,
};

const MIN_STARTUP_TIMEOUT_MS: u64 = 1_000;
const MAX_STARTUP_TIMEOUT_MS: u64 = 300_000;
const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 45_000;
const MAX_STATIC_ARGS: usize = 64;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PartialAcpSection {
    pub agents: BTreeMap<String, PartialAcpAgentSection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PartialAcpAgentSection {
    pub enabled: Option<bool>,
    pub label: Option<String>,
    pub executable: Option<String>,
    pub args: Option<Vec<String>>,
    pub image: Option<String>,
    pub startup_timeout_ms: Option<u64>,
    pub add_dir_flag: Option<String>,
}

impl PartialAcpSection {
    pub fn merge(&mut self, higher: Self) {
        for (id, agent) in higher.agents {
            self.agents.insert(id, agent);
        }
    }

    pub fn resolve(self) -> AcpConfig {
        let agents = self
            .agents
            .into_iter()
            .map(|(id, raw)| {
                let label = raw.label.unwrap_or_else(|| id.clone());
                let executable = raw.executable.unwrap_or_default();
                let startup_timeout = Duration::from_millis(
                    raw.startup_timeout_ms.unwrap_or(DEFAULT_STARTUP_TIMEOUT_MS),
                );
                let cfg = AcpAgentConfig {
                    id: id.clone(),
                    is_enabled: raw.enabled.unwrap_or(true),
                    label,
                    executable,
                    args: raw.args.unwrap_or_default(),
                    image: raw.image,
                    startup_timeout,
                    add_dir_flag: raw.add_dir_flag,
                };
                (id, cfg)
            })
            .collect();
        AcpConfig { agents }
    }
}

/// Operator-registered Generic ACP CLI agent configuration (`[acp.agents.<id>]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAgentConfig {
    pub id: String,
    pub is_enabled: bool,
    pub label: String,
    pub executable: String,
    pub args: Vec<String>,
    pub image: Option<String>,
    pub startup_timeout: Duration,
    pub add_dir_flag: Option<String>,
}

impl AcpAgentConfig {
    pub fn docker_image<'a>(&'a self, docker: &'a DockerConfig) -> Option<&'a str> {
        self.image.as_deref().or(docker.default_image.as_deref())
    }

    pub fn kubernetes_image<'a>(
        &'a self,
        kubernetes: &'a crate::KubernetesRuntimeConfig,
    ) -> Option<&'a str> {
        self.image
            .as_deref()
            .or(kubernetes.default_image.as_deref())
    }

    pub fn libvirt_image<'a>(&'a self, libvirt: &'a LibvirtRuntimeConfig) -> Option<&'a str> {
        match libvirt.image_source {
            LibvirtImageSource::OciContainer => {
                self.image.as_deref().or(libvirt.default_image.as_deref())
            }
            LibvirtImageSource::VmDisk => libvirt.default_image.as_deref(),
        }
    }

    pub fn firecracker_image<'a>(&'a self, fc: &'a FirecrackerRuntimeConfig) -> Option<&'a str> {
        match &fc.boot_source {
            crate::FirecrackerBootSource::OciImage { default_image, .. } => {
                self.image.as_deref().or(default_image.as_deref())
            }
            crate::FirecrackerBootSource::ByoDrive { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpConfig {
    pub agents: BTreeMap<String, AcpAgentConfig>,
}

impl AcpConfig {
    pub fn is_any_enabled(&self) -> bool {
        self.agents.values().any(|agent| agent.is_enabled)
    }

    pub fn enabled_agents(&self) -> impl Iterator<Item = &AcpAgentConfig> {
        self.agents.values().filter(|agent| agent.is_enabled)
    }

    /// Public `{id, label}` metadata advertised over heartbeats (never exposes host paths or args).
    pub fn descriptors(&self) -> Vec<AcpAgentDescriptor> {
        self.enabled_agents()
            .map(|agent| AcpAgentDescriptor {
                id: agent.id.clone(),
                label: agent.label.clone(),
            })
            .collect()
    }
}

pub(crate) fn ensure_acp(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    if config.acp.agents.len() > MAX_ACP_AGENTS {
        return Err(ConfigError::field(
            "acp.agents",
            "allows at most 32 ACP agents",
        ));
    }
    for (id, agent) in &config.acp.agents {
        if id != &agent.id || !is_valid_acp_agent_id(id) {
            return Err(ConfigError::field(
                "acp.agents",
                "agent IDs must be valid lowercase ASCII slugs (1..=64 bytes)",
            ));
        }
        if agent.label.trim().is_empty()
            || agent.label.len() > 128
            || agent.label.chars().any(char::is_control)
        {
            return Err(ConfigError::field(
                "acp.agents.label",
                "must be non-empty printable text up to 128 bytes",
            ));
        }
        if agent.executable.trim().is_empty()
            || agent.executable.len() > 4_096
            || agent.executable.chars().any(char::is_control)
        {
            return Err(ConfigError::field(
                "acp.agents.executable",
                "must be a non-empty command name or path",
            ));
        }
        if agent.args.len() > MAX_STATIC_ARGS
            || agent
                .args
                .iter()
                .any(|arg| arg.len() > 1_024 || arg.chars().any(char::is_control))
        {
            return Err(ConfigError::field(
                "acp.agents.args",
                "must contain at most 64 printable arguments up to 1024 bytes each",
            ));
        }
        let timeout_ms = u64::try_from(agent.startup_timeout.as_millis()).unwrap_or(u64::MAX);
        if !(MIN_STARTUP_TIMEOUT_MS..=MAX_STARTUP_TIMEOUT_MS).contains(&timeout_ms) {
            return Err(ConfigError::field(
                "acp.agents.startup_timeout_ms",
                "must be between 1000 and 300000 milliseconds",
            ));
        }
        if let Some(flag) = &agent.add_dir_flag
            && (flag.trim().is_empty()
                || flag.len() > 64
                || flag.chars().any(|c| c.is_control() || c.is_whitespace()))
        {
            return Err(ConfigError::field(
                "acp.agents.add_dir_flag",
                "must be a valid CLI flag without whitespace or control characters",
            ));
        }
        if let Some(image) = &agent.image
            && orch_image_ref::ensure_digest_pinned(image).is_err()
        {
            return Err(ConfigError::field(
                "acp.agents.image",
                "must be pinned with an sha256 digest",
            ));
        }
        if agent.is_enabled {
            match config.backend {
                BackendSelection::Docker | BackendSelection::Podman
                    if agent.docker_image(config.container()).is_none() =>
                {
                    return Err(ConfigError::field(
                        "acp.agents.image",
                        "every enabled container ACP agent requires a pinned image",
                    ));
                }
                BackendSelection::Kubernetes
                    if agent.kubernetes_image(&config.kubernetes).is_none() =>
                {
                    return Err(ConfigError::field(
                        "acp.agents.image",
                        "every enabled Kubernetes ACP agent requires a pinned image",
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
