use deployer::DeployError;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::{
    fmt,
    path::{Component, Path, PathBuf},
};
use url::Url;

const DEFAULT_TIMEOUT_SECS: u64 = 60;
const MIN_TIMEOUT_SECS: u64 = 5;
const MAX_TIMEOUT_SECS: u64 = 300;
const MAX_ENDPOINT_BYTES: usize = 2_048;
const MAX_DISPLAY_PROVIDER_BYTES: usize = 32;
const MAX_PROVIDER_CONFIG_BYTES: usize = 16_384;
const MAX_PROVIDER_CONFIG_DEPTH: usize = 16;

const fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

/// Configuration for the versioned external HTTP/mTLS compute provisioner bridge.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalDeployConfig {
    #[serde(deserialize_with = "deserialize_endpoint")]
    pub endpoint: Url,
    pub ca_file: PathBuf,
    pub token_file: PathBuf,
    #[serde(default)]
    pub client_cert_file: Option<PathBuf>,
    #[serde(default)]
    pub client_key_file: Option<PathBuf>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub display_provider: Option<String>,
    #[serde(default)]
    pub provider_config: Option<Value>,
    #[cfg(test)]
    #[serde(skip)]
    pub(crate) allow_test_loopback_http: bool,
}

impl fmt::Debug for ExternalDeployConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("ExternalDeployConfig");
        debug
            .field("endpoint", &self.endpoint.as_str())
            .field("ca_file", &self.ca_file)
            .field("token_file", &self.token_file)
            .field("client_cert_file", &self.client_cert_file)
            .field("client_key_file", &self.client_key_file)
            .field("timeout_secs", &self.timeout_secs)
            .field("display_provider", &self.display_provider)
            .field(
                "provider_config",
                &self.provider_config.as_ref().map(|_| "<redacted>"),
            );
        #[cfg(test)]
        debug.field("allow_test_loopback_http", &self.allow_test_loopback_http);
        debug.finish()
    }
}

impl ExternalDeployConfig {
    /// Validate endpoint, TLS/token paths, timeout bounds, provider label, and opaque config limits.
    pub fn validate(&self) -> Result<(), DeployError> {
        self.validate_internal(false)
    }

    /// Return the trimmed display provider label if configured.
    pub fn normalized_display_provider(&self) -> Option<String> {
        self.display_provider
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
    }

    pub(crate) fn ensure_valid_for_request(&self) -> Result<(), DeployError> {
        #[cfg(test)]
        {
            self.validate_internal(self.allow_test_loopback_http)
        }
        #[cfg(not(test))]
        {
            self.validate()
        }
    }

    #[cfg(test)]
    pub(crate) fn is_test_loopback_http(&self) -> bool {
        self.allow_test_loopback_http && is_loopback_http_url(&self.endpoint)
    }

    fn validate_internal(&self, allow_loopback_http: bool) -> Result<(), DeployError> {
        if !is_valid_endpoint(&self.endpoint, allow_loopback_http)
            || !is_clean_absolute_path(&self.ca_file)
            || !is_clean_absolute_path(&self.token_file)
            || !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&self.timeout_secs)
        {
            return Err(DeployError::Invalid);
        }
        match (&self.client_cert_file, &self.client_key_file) {
            (Some(cert), Some(key)) => {
                if !is_clean_absolute_path(cert) || !is_clean_absolute_path(key) {
                    return Err(DeployError::Invalid);
                }
            }
            (None, None) => {}
            _ => return Err(DeployError::Invalid),
        }
        if let Some(label) = self.display_provider.as_deref()
            && !is_valid_display_provider(label)
        {
            return Err(DeployError::Invalid);
        }
        if let Some(config) = &self.provider_config
            && !is_valid_provider_config(config)
        {
            return Err(DeployError::Invalid);
        }
        Ok(())
    }
}

fn deserialize_endpoint<'de, D>(deserializer: D) -> Result<Url, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    // Reject traversal, duplicate slashes, or encoded dot/slash sequences before WHATWG normalization.
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(&raw);
    let raw_path = rest.find('/').map_or("", |idx| &rest[idx..]);
    let lower = rest.to_ascii_lowercase();
    if raw.len() > MAX_ENDPOINT_BYTES
        || raw.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || rest.contains("..")
        || rest.contains("//")
        || rest.contains('\\')
        || raw_path.split('/').any(|seg| seg == "." || seg == "..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err(serde::de::Error::custom("invalid external endpoint"));
    }
    Url::parse(&raw).map_err(serde::de::Error::custom)
}

fn is_valid_endpoint(url: &Url, allow_loopback_http: bool) -> bool {
    let raw = url.as_str();
    let scheme_ok = url.scheme() == "https" || (allow_loopback_http && is_loopback_http_url(url));
    if !scheme_ok
        || raw.len() > MAX_ENDPOINT_BYTES
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || raw.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return false;
    }
    let path = url.path();
    let lower_path = path.to_ascii_lowercase();
    !path.contains("//")
        && !path.contains('\\')
        && !path.contains("..")
        && !lower_path.contains("%2e")
        && !lower_path.contains("%2f")
        && !lower_path.contains("%5c")
        && !path.split('/').any(|seg| seg == "." || seg == "..")
}

fn is_loopback_http_url(url: &Url) -> bool {
    url.scheme() == "http"
        && matches!(
            url.host_str(),
            Some("127.0.0.1" | "::1" | "[::1]" | "localhost")
        )
}

fn is_clean_absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && path
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
        && path
            .to_str()
            .is_some_and(|text| !text.is_empty() && !text.bytes().any(|b| b < 0x20 || b == 0x7f))
}

fn is_valid_display_provider(raw: &str) -> bool {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_DISPLAY_PROVIDER_BYTES
        || trimmed.contains("  ")
        || !trimmed
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !trimmed
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
    {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-'))
}

fn is_valid_provider_config(value: &Value) -> bool {
    if json_depth(value, 1) > MAX_PROVIDER_CONFIG_DEPTH {
        return false;
    }
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= MAX_PROVIDER_CONFIG_BYTES)
}

fn json_depth(value: &Value, depth: usize) -> usize {
    if depth > MAX_PROVIDER_CONFIG_DEPTH {
        return depth;
    }
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| json_depth(item, depth + 1))
            .max()
            .unwrap_or(depth),
        Value::Object(map) => map
            .values()
            .map(|item| json_depth(item, depth + 1))
            .max()
            .unwrap_or(depth),
        _ => depth,
    }
}
