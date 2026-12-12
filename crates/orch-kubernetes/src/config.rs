use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use orch_runtime::{ResourceLimits, RuntimeError};
use url::Url;

/// Pod DNS policy applied to created Kubernetes harness pods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PodDnsPolicy {
    ClusterFirst,
    Default,
    None,
}

impl PodDnsPolicy {
    pub const fn as_k8s_str(self) -> &'static str {
        match self {
            Self::ClusterFirst => "ClusterFirst",
            Self::Default => "Default",
            Self::None => "None",
        }
    }
}

/// Configuration for the Kubernetes / k3s execution runtime backend.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct KubernetesBackendConfig {
    pub api_url: String,
    pub namespace: String,
    pub token_file: PathBuf,
    pub ca_file: PathBuf,
    pub default_image: Option<String>,
    pub default_limits: ResourceLimits,
    pub ephemeral_storage_bytes: u64,
    pub tmpfs_bytes: u64,
    pub runtime_class_name: Option<String>,
    pub service_account_name: Option<String>,
    pub dns_policy: PodDnsPolicy,
    pub dns_nameservers: Vec<String>,
    pub dns_searches: Vec<String>,
    pub image_pull_secrets: Vec<String>,
    pub active_deadline_seconds: Option<u64>,
    pub termination_grace_seconds: u64,
    pub startup_timeout: Duration,
    pub destroy_timeout: Duration,
    pub poll_interval: Duration,
    pub is_network_policy_enforcement_enabled: bool,
    pub is_network_policy_cluster_dns_allowed: bool,
    pub is_exec_pty_enabled: bool,
    pub is_port_forward_enabled: bool,
    pub workspace_secret_max_bytes: usize,
}

impl KubernetesBackendConfig {
    pub fn ensure_valid(&self) -> Result<Url, RuntimeError> {
        let url = ensure_api_url(&self.api_url, true)?;
        self.ensure_common_fields()?;
        Ok(url)
    }

    /// Validate fields independent of TLS transport (used by both production and HTTP test constructors).
    pub(crate) fn ensure_common_fields(&self) -> Result<(), RuntimeError> {
        if !is_dns_label(&self.namespace) {
            return Err(RuntimeError::invalid(
                "kubernetes.namespace",
                "must be a valid lowercase Kubernetes DNS label",
            ));
        }
        if !self.token_file.is_absolute() {
            return Err(RuntimeError::invalid(
                "kubernetes.token_file",
                "must be an absolute path",
            ));
        }
        if !self.ca_file.is_absolute() {
            return Err(RuntimeError::invalid(
                "kubernetes.ca_file",
                "must be an absolute path",
            ));
        }
        if let Some(image) = &self.default_image
            && orch_image_ref::ensure_digest_pinned(image).is_err()
        {
            return Err(RuntimeError::invalid(
                "kubernetes.default_image",
                "must be pinned with an sha256 digest",
            ));
        }
        ensure_limits(self)?;
        ensure_optional_subdomain(
            self.runtime_class_name.as_deref(),
            "kubernetes.runtime_class_name",
        )?;
        ensure_optional_subdomain(
            self.service_account_name.as_deref(),
            "kubernetes.service_account_name",
        )?;
        ensure_dns(self)?;
        if self.image_pull_secrets.len() > 16
            || self
                .image_pull_secrets
                .iter()
                .any(|name| !is_dns_subdomain(name))
        {
            return Err(RuntimeError::invalid(
                "kubernetes.image_pull_secrets",
                "requires at most 16 valid Kubernetes secret names",
            ));
        }
        if self
            .active_deadline_seconds
            .is_some_and(|secs| !(1..=604_800).contains(&secs))
        {
            return Err(RuntimeError::invalid(
                "kubernetes.active_deadline_seconds",
                "must be between 1 and 604800 seconds",
            ));
        }
        if !(1..=300).contains(&self.termination_grace_seconds) {
            return Err(RuntimeError::invalid(
                "kubernetes.termination_grace_seconds",
                "must be between 1 and 300 seconds",
            ));
        }
        if self.startup_timeout.is_zero()
            || self.destroy_timeout.is_zero()
            || self.poll_interval.is_zero()
        {
            return Err(RuntimeError::invalid(
                "kubernetes.timeouts",
                "timeouts and poll interval must be greater than zero",
            ));
        }
        if !(1_024..=1_048_576).contains(&self.workspace_secret_max_bytes) {
            return Err(RuntimeError::invalid(
                "kubernetes.workspace_secret_max_bytes",
                "must be between 1024 and 1048576 bytes",
            ));
        }
        Ok(())
    }
}

pub(crate) fn ensure_api_url(raw: &str, require_https: bool) -> Result<Url, RuntimeError> {
    let parsed = Url::parse(raw)
        .map_err(|_| RuntimeError::invalid("kubernetes.api_url", "must be a valid URL"))?;
    let scheme_ok = if require_https {
        parsed.scheme() == "https"
    } else {
        matches!(parsed.scheme(), "http" | "https")
    };
    if !scheme_ok
        || parsed.host().is_none()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(RuntimeError::invalid(
            "kubernetes.api_url",
            "must be an HTTPS origin without credentials, path, query, or fragment",
        ));
    }
    Ok(parsed)
}

fn ensure_limits(config: &KubernetesBackendConfig) -> Result<(), RuntimeError> {
    if config.default_limits.memory_bytes == Some(0)
        || config.ephemeral_storage_bytes == 0
        || config.tmpfs_bytes == 0
    {
        return Err(RuntimeError::invalid(
            "kubernetes.resource_limits",
            "memory, ephemeral storage, and tmpfs limits must be greater than zero",
        ));
    }
    if config
        .default_limits
        .cpu_cores
        .is_some_and(|cores| !cores.is_finite() || cores <= 0.0 || cores > 1_024.0)
    {
        return Err(RuntimeError::invalid(
            "kubernetes.resource_limits",
            "cpu_cores must be finite and between 0 and 1024",
        ));
    }
    if config.default_limits.pids.is_some() {
        return Err(RuntimeError::Unsupported("Kubernetes per-pod PID limits"));
    }
    Ok(())
}

fn ensure_dns(config: &KubernetesBackendConfig) -> Result<(), RuntimeError> {
    if config.dns_nameservers.len() > 3
        || config
            .dns_nameservers
            .iter()
            .any(|addr| addr.parse::<IpAddr>().is_err())
    {
        return Err(RuntimeError::invalid(
            "kubernetes.dns_nameservers",
            "requires at most 3 valid IP addresses",
        ));
    }
    if config.dns_policy == PodDnsPolicy::None && config.dns_nameservers.is_empty() {
        return Err(RuntimeError::invalid(
            "kubernetes.dns_nameservers",
            "is required when dns_policy is none",
        ));
    }
    if config.dns_searches.len() > 6
        || config
            .dns_searches
            .iter()
            .any(|search| !is_dns_subdomain(search))
    {
        return Err(RuntimeError::invalid(
            "kubernetes.dns_searches",
            "requires at most 6 valid DNS search domains",
        ));
    }
    Ok(())
}

fn ensure_optional_subdomain(value: Option<&str>, field: &'static str) -> Result<(), RuntimeError> {
    if let Some(name) = value
        && !is_dns_subdomain(name)
    {
        return Err(RuntimeError::invalid(
            field,
            "must be a valid lowercase Kubernetes DNS subdomain",
        ));
    }
    Ok(())
}

pub(crate) fn is_dns_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

pub(crate) fn is_dns_subdomain(value: &str) -> bool {
    !value.is_empty() && value.len() <= 253 && value.split('.').all(is_dns_label)
}
