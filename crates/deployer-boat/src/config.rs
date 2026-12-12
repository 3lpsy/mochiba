use deployer::DeployError;
use serde::{Deserialize, Deserializer};
use std::{
    fmt,
    path::{Component, Path, PathBuf},
};
use url::Url;

pub(crate) const DEFAULT_API_URL: &str = "https://boat.dev/api/v1";
pub(crate) const DEFAULT_TTL_SECONDS: u64 = 3_600;
pub(crate) const MIN_TTL_SECONDS: u64 = 60;
pub(crate) const MAX_TTL_SECONDS: u64 = 86_400;
pub(crate) const DEFAULT_READY_TIMEOUT_SECS: u64 = 90;
pub(crate) const MIN_READY_TIMEOUT_SECS: u64 = 10;
pub(crate) const MAX_READY_TIMEOUT_SECS: u64 = 300;
pub(crate) const DEFAULT_GATEHOUSE_BIN: &str = "/usr/local/bin/gatehouse";
pub(crate) const MAX_GATEHOUSE_BIN_BYTES: usize = 256;
const MAX_ORG_BYTES: usize = 128;
const MAX_SANDBOX_TYPE_BYTES: usize = 64;
const MAX_SNAPSHOT_BYTES: usize = 128;

/// Configuration for the `boat.dev` on-demand microVM provisioner backend.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoatDeployConfig {
    #[serde(default = "default_api_url", deserialize_with = "deserialize_api_url")]
    pub api: Url,
    pub token_file: PathBuf,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    #[serde(default)]
    pub org: Option<String>,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
    #[serde(default = "default_ready_timeout_secs")]
    pub ready_timeout_secs: u64,
    #[serde(default = "default_gatehouse_bin")]
    pub gatehouse_bin: PathBuf,
    #[serde(default, rename = "type")]
    pub sandbox_type: Option<String>,
    #[serde(default)]
    pub snapshot: Option<String>,
}

impl fmt::Debug for BoatDeployConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoatDeployConfig")
            .field("api", &self.api.as_str())
            .field("token_file", &self.token_file)
            .field("ca_file", &self.ca_file)
            .field("org", &self.org)
            .field("ttl_seconds", &self.ttl_seconds)
            .field("ready_timeout_secs", &self.ready_timeout_secs)
            .field("gatehouse_bin", &self.gatehouse_bin)
            .field("sandbox_type", &self.sandbox_type)
            .field("snapshot", &self.snapshot)
            .finish()
    }
}

impl BoatDeployConfig {
    /// Returns the effective sandbox TTL, falling back to the standalone default.
    pub fn effective_ttl_seconds(&self) -> u64 {
        self.ttl_seconds.unwrap_or(DEFAULT_TTL_SECONDS)
    }

    /// Validates API origin, private file paths, timeouts, binary path, and optional identifiers.
    pub fn validate(&self) -> Result<(), DeployError> {
        if !is_valid_api_url(&self.api)
            || !is_clean_absolute_path(&self.token_file)
            || self
                .ca_file
                .as_deref()
                .is_some_and(|path| !is_clean_absolute_path(path))
            || self
                .ttl_seconds
                .is_some_and(|ttl| !(MIN_TTL_SECONDS..=MAX_TTL_SECONDS).contains(&ttl))
            || !(MIN_READY_TIMEOUT_SECS..=MAX_READY_TIMEOUT_SECS).contains(&self.ready_timeout_secs)
            || !is_valid_gatehouse_bin(&self.gatehouse_bin)
            || self
                .org
                .as_deref()
                .is_some_and(|org| !is_valid_identifier(org, MAX_ORG_BYTES, b"._-"))
            || self
                .sandbox_type
                .as_deref()
                .is_some_and(|tier| !is_valid_identifier(tier, MAX_SANDBOX_TYPE_BYTES, b"._-"))
            || self
                .snapshot
                .as_deref()
                .is_some_and(|snap| !is_valid_snapshot(snap))
        {
            return Err(DeployError::Invalid);
        }
        Ok(())
    }

    /// Returns a validated base URL ending with `/` so `Url::join("sandboxes")` preserves `/api/v1/`.
    pub(crate) fn normalized_base_url(&self) -> Result<Url, DeployError> {
        self.validate()?;
        let mut base = self.api.clone();
        if !base.path().ends_with('/') {
            let with_slash = format!("{}/", base.path());
            base.set_path(&with_slash);
        }
        Ok(base)
    }
}

fn default_api_url() -> Url {
    Url::parse(DEFAULT_API_URL).expect("static default boat.dev API URL")
}

const fn default_ready_timeout_secs() -> u64 {
    DEFAULT_READY_TIMEOUT_SECS
}

fn default_gatehouse_bin() -> PathBuf {
    PathBuf::from(DEFAULT_GATEHOUSE_BIN)
}

fn deserialize_api_url<'de, D>(deserializer: D) -> Result<Url, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    if raw.bytes().any(|b| b <= 0x20 || b == 0x7f) || raw.split(['/', '\\']).any(is_dot_segment) {
        return Err(serde::de::Error::custom(
            "api url must not contain control/whitespace bytes or dot path segments",
        ));
    }
    Url::parse(&raw).map_err(serde::de::Error::custom)
}

fn is_valid_api_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && !url.path().contains("..")
        && url
            .path_segments()
            .is_none_or(|mut segments| !segments.any(is_dot_segment))
}

fn is_dot_segment(segment: &str) -> bool {
    segment == "."
        || segment == ".."
        || segment.eq_ignore_ascii_case("%2e")
        || segment.eq_ignore_ascii_case("%2e%2e")
        || segment.eq_ignore_ascii_case(".%2e")
        || segment.eq_ignore_ascii_case("%2e.")
}

pub(crate) fn is_clean_absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && path
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
        && path
            .to_str()
            .is_some_and(|text| !text.is_empty() && !text.bytes().any(|b| b < 0x20 || b == 0x7f))
}

pub(crate) fn is_valid_gatehouse_bin(path: &Path) -> bool {
    is_clean_absolute_path(path)
        && path.to_str().is_some_and(|text| {
            text.len() <= MAX_GATEHOUSE_BIN_BYTES
                && !text.ends_with('/')
                && !text.contains("//")
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        })
}

fn is_valid_identifier(value: &str, max_bytes: usize, extra: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

fn is_valid_snapshot(value: &str) -> bool {
    is_valid_identifier(value, MAX_SNAPSHOT_BYTES, b"._:/-") && !value.contains("..")
}
