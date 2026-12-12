use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};

use deployer::DeployError;
use gatehouse_wire::EgressPlacement;
use serde::Deserialize;
use url::Url;

const DEFAULT_PIDS_LIMIT: u32 = 512;
const MIN_CPU_MILLIS: u32 = 10;
const MAX_CPU_MILLIS: u32 = 64_000;
const MIN_MEMORY_MIB: u32 = 64;
const MAX_MEMORY_MIB: u32 = 262_144;
const MIN_PIDS_LIMIT: u32 = 32;
const MAX_PIDS_LIMIT: u32 = 65_536;
const MAX_NETWORK_BYTES: usize = 128;
const MAX_EXTRA_HOSTS: usize = 16;
const MAX_ENDPOINT_BYTES: usize = 2_048;

const fn default_pids_limit() -> u32 {
    DEFAULT_PIDS_LIMIT
}

/// Supported single-host OCI container engines for on-demand orchestrators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerEngine {
    Docker,
    Podman,
}

impl ContainerEngine {
    pub fn default_binary(self) -> &'static Path {
        match self {
            Self::Docker => Path::new("/usr/bin/docker"),
            Self::Podman => Path::new("/usr/bin/podman"),
        }
    }

    pub const fn label_value(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

/// Template configuration shared by the single-host Docker and Podman deployers.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerDeployConfig {
    #[serde(default)]
    pub binary: Option<PathBuf>,
    pub image: String,
    pub state_dir: PathBuf,
    pub cpu_millis: u32,
    pub memory_mib: u32,
    #[serde(default = "default_pids_limit")]
    pub pids_limit: u32,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub registry_auth_file: Option<PathBuf>,
    #[serde(default)]
    pub extra_hosts: Vec<String>,
    #[serde(default)]
    pub egress_placement: Option<EgressPlacement>,
}

impl ContainerDeployConfig {
    /// Validate container deployer configuration at template registration and launch boundaries.
    pub fn validate(&self) -> Result<(), DeployError> {
        if let Some(binary) = &self.binary
            && !is_clean_absolute_path(binary)
        {
            return Err(DeployError::Invalid);
        }
        orch_image_ref::ensure_digest_pinned(&self.image).map_err(|_| DeployError::Invalid)?;
        if !is_safe_state_dir_path(&self.state_dir)
            || !(MIN_CPU_MILLIS..=MAX_CPU_MILLIS).contains(&self.cpu_millis)
            || !(MIN_MEMORY_MIB..=MAX_MEMORY_MIB).contains(&self.memory_mib)
            || !(MIN_PIDS_LIMIT..=MAX_PIDS_LIMIT).contains(&self.pids_limit)
        {
            return Err(DeployError::Invalid);
        }
        if let Some(network) = &self.network
            && !is_valid_network_name(network)
        {
            return Err(DeployError::Invalid);
        }
        if let Some(auth_file) = &self.registry_auth_file
            && !is_clean_absolute_path(auth_file)
        {
            return Err(DeployError::Invalid);
        }
        if self.extra_hosts.len() > MAX_EXTRA_HOSTS
            || self
                .extra_hosts
                .iter()
                .any(|entry| !is_valid_extra_host(entry))
        {
            return Err(DeployError::Invalid);
        }
        // Single-host container JIT workers must keep secret injection in Gatehouse (Tier 2).
        if matches!(self.egress_placement, Some(EgressPlacement::Orchestrator)) {
            return Err(DeployError::Invalid);
        }
        Ok(())
    }

    pub fn effective_binary(&self, engine: ContainerEngine) -> &Path {
        self.binary
            .as_deref()
            .unwrap_or_else(|| engine.default_binary())
    }

    /// Format `cpu_millis` cleanly for `--cpus` (e.g. `1500` -> `"1.5"`, `2000` -> `"2"`).
    pub(crate) fn formatted_cpus(&self) -> String {
        let whole = self.cpu_millis / 1_000;
        let millis = self.cpu_millis % 1_000;
        if millis == 0 {
            return whole.to_string();
        }
        let frac = format!("{millis:03}");
        let trimmed = frac.trim_end_matches('0');
        format!("{whole}.{trimmed}")
    }
}

/// Validate an origin-only HTTPS control endpoint matching `workers::config::load_registry`.
pub(crate) fn ensure_valid_endpoint(endpoint: &str) -> Result<(), DeployError> {
    if endpoint.len() > MAX_ENDPOINT_BYTES
        || endpoint
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(DeployError::Invalid);
    }
    let parsed = Url::parse(endpoint).map_err(|_| DeployError::Invalid)?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

fn is_clean_absolute_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    path.is_absolute()
        && path.parent().is_some()
        && !text.ends_with('/')
        && !text.contains("//")
        && !is_ascii_control_present(text)
        && path
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
}

fn is_safe_state_dir_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    is_clean_absolute_path(path) && !text.contains(',') && !text.contains('"')
}

/// Strict container network allowlist blocking CSV/key=value option injection and `host`/`none`.
fn is_valid_network_name(network: &str) -> bool {
    let bytes = network.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_NETWORK_BYTES
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        && !network.eq_ignore_ascii_case("host")
        && !network.eq_ignore_ascii_case("none")
}

fn is_valid_extra_host(entry: &str) -> bool {
    if entry.is_empty()
        || entry
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let Some((host, target)) = entry.split_once(':') else {
        return false;
    };
    is_valid_dns_hostname(host) && (target == "host-gateway" || target.parse::<IpAddr>().is_ok())
}

fn is_valid_dns_hostname(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            let bytes = label.as_bytes();
            !bytes.is_empty()
                && bytes.len() <= 63
                && bytes[0].is_ascii_alphanumeric()
                && bytes[bytes.len() - 1].is_ascii_alphanumeric()
                && bytes
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        })
}

fn is_ascii_control_present(value: &str) -> bool {
    value.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
}
