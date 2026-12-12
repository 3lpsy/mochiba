use std::net::IpAddr;

use url::Url;

use super::KubernetesRuntimeConfig;
use crate::{ConfigError, KubernetesDnsPolicy};

pub(crate) fn ensure_kubernetes(
    config: &KubernetesRuntimeConfig,
    is_active: bool,
) -> Result<(), ConfigError> {
    match &config.api_url {
        Some(raw) => ensure_api_url(raw)?,
        None if is_active => {
            return Err(ConfigError::field(
                "kubernetes.api_url",
                "is required when the Kubernetes backend is selected",
            ));
        }
        None => {}
    }
    if !is_dns_label(&config.namespace) {
        return Err(ConfigError::field(
            "kubernetes.namespace",
            "must be a valid lowercase Kubernetes DNS label",
        ));
    }
    if !config.token_file.is_absolute() || !config.ca_file.is_absolute() {
        return Err(ConfigError::field(
            "kubernetes.token_file/ca_file",
            "must be absolute paths",
        ));
    }
    if let Some(image) = &config.default_image
        && orch_image_ref::ensure_digest_pinned(image).is_err()
    {
        return Err(ConfigError::field(
            "kubernetes.default_image",
            "must be pinned with a sha256 digest",
        ));
    }
    if config.memory_bytes == 0
        || config.ephemeral_storage_bytes == 0
        || config.tmpfs_bytes == 0
        || !config.cpu_cores.is_finite()
        || config.cpu_cores <= 0.0
        || config.cpu_cores > 1_024.0
    {
        return Err(ConfigError::field(
            "kubernetes",
            "resource limits must be finite and greater than zero",
        ));
    }
    if config.uid == 0 || config.gid == 0 {
        return Err(ConfigError::field(
            "kubernetes.uid/gid",
            "Kubernetes pods must run as a non-root UID and GID",
        ));
    }
    ensure_optional_subdomain(
        config.runtime_class_name.as_deref(),
        "kubernetes.runtime_class_name",
    )?;
    ensure_optional_subdomain(
        config.service_account_name.as_deref(),
        "kubernetes.service_account_name",
    )?;
    ensure_dns_config(config)?;
    if config.image_pull_secrets.len() > 16
        || config
            .image_pull_secrets
            .iter()
            .any(|name| !is_dns_subdomain(name))
    {
        return Err(ConfigError::field(
            "kubernetes.image_pull_secrets",
            "requires at most 16 valid Kubernetes secret names",
        ));
    }
    if config
        .active_deadline_seconds
        .is_some_and(|seconds| !(1..=604_800).contains(&seconds))
    {
        return Err(ConfigError::field(
            "kubernetes.active_deadline_seconds",
            "must be between 1 and 604800 seconds",
        ));
    }
    if !(1..=300).contains(&config.termination_grace_seconds) {
        return Err(ConfigError::field(
            "kubernetes.termination_grace_seconds",
            "must be between 1 and 300 seconds",
        ));
    }
    if !(1_024..=1_048_576).contains(&config.workspace_secret_max_bytes) {
        return Err(ConfigError::field(
            "kubernetes.workspace_secret_max_bytes",
            "must be between 1024 and 1048576 bytes",
        ));
    }
    Ok(())
}

fn ensure_api_url(raw: &str) -> Result<(), ConfigError> {
    let parsed = Url::parse(raw)
        .map_err(|_| ConfigError::field("kubernetes.api_url", "must be a valid HTTPS origin"))?;
    if parsed.scheme() != "https"
        || parsed.host().is_none()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ConfigError::field(
            "kubernetes.api_url",
            "must be an HTTPS origin without credentials, path, query, or fragment",
        ));
    }
    Ok(())
}

fn ensure_dns_config(config: &KubernetesRuntimeConfig) -> Result<(), ConfigError> {
    if config.dns_nameservers.len() > 3
        || config
            .dns_nameservers
            .iter()
            .any(|address| address.parse::<IpAddr>().is_err())
    {
        return Err(ConfigError::field(
            "kubernetes.dns_nameservers",
            "requires at most 3 valid IP addresses",
        ));
    }
    if config.dns_policy == KubernetesDnsPolicy::None && config.dns_nameservers.is_empty() {
        return Err(ConfigError::field(
            "kubernetes.dns_nameservers",
            "is required when kubernetes.dns_policy is none",
        ));
    }
    if config.dns_searches.len() > 6
        || config
            .dns_searches
            .iter()
            .any(|search| !is_dns_subdomain(search))
    {
        return Err(ConfigError::field(
            "kubernetes.dns_searches",
            "requires at most 6 valid DNS search domains",
        ));
    }
    Ok(())
}

fn ensure_optional_subdomain(value: Option<&str>, field: &'static str) -> Result<(), ConfigError> {
    if let Some(name) = value
        && !is_dns_subdomain(name)
    {
        return Err(ConfigError::field(
            field,
            "must be a valid lowercase Kubernetes DNS subdomain",
        ));
    }
    Ok(())
}

fn is_dns_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn is_dns_subdomain(value: &str) -> bool {
    !value.is_empty() && value.len() <= 253 && value.split('.').all(is_dns_label)
}
