use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use crate::{Gatehouse, ServerError};

const MAX_CA_FILE_BYTES: usize = 256 * 1024;
const DEFAULT_ARCHIVE_LIMIT: usize = 16 * 1024 * 1024;

/// Custom allowlisted Git host archive template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHostKind {
    ForgejoGitea,
    GitLab,
}

/// Outbound network and TLS policy for remote catalog asset fetches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAssetFetchPolicy {
    pub allow_private_ips: bool,
    pub allow_insecure_http: bool,
    pub extra_ca_pem: Option<String>,
    pub allowed_private_hosts: BTreeSet<String>,
    pub allowed_git_hosts: BTreeMap<String, GitHostKind>,
    pub dns_timeout: Duration,
    pub request_timeout: Duration,
    pub on_attach_timeout: Duration,
    pub max_asset_bytes: usize,
    pub max_archive_bytes: usize,
}

impl Default for RemoteAssetFetchPolicy {
    fn default() -> Self {
        Self {
            allow_private_ips: false,
            allow_insecure_http: false,
            extra_ca_pem: None,
            allowed_private_hosts: BTreeSet::new(),
            allowed_git_hosts: BTreeMap::new(),
            dns_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(20),
            on_attach_timeout: Duration::from_secs(15),
            max_asset_bytes: gatehouse_wire::MAX_ASSET_BYTES,
            max_archive_bytes: DEFAULT_ARCHIVE_LIMIT,
        }
    }
}

impl RemoteAssetFetchPolicy {
    /// Explicit local-test policy allowing loopback HTTP/HTTPS fetches on ephemeral ports.
    pub fn for_local_http_test() -> Self {
        Self {
            allow_private_ips: true,
            allow_insecure_http: true,
            ..Self::default()
        }
    }

    pub fn is_private_host_allowed(&self, host: &str, port: u16) -> bool {
        if self.allow_private_ips {
            return true;
        }
        let host = host.to_ascii_lowercase();
        let host_port = format!("{host}:{port}");
        self.allowed_private_hosts.contains(&host)
            || self.allowed_private_hosts.contains(&host_port)
    }

    pub fn is_port_allowed(&self, host: &str, port: u16) -> bool {
        if port == 443 || (self.allow_insecure_http && port == 80) || self.allow_private_ips {
            return true;
        }
        let host_port = format!("{}:{port}", host.to_ascii_lowercase());
        self.allowed_private_hosts.contains(&host_port)
            || self.allowed_git_hosts.contains_key(&host_port)
    }

    pub fn git_host_kind(&self, host: &str, port: u16) -> Option<GitHostKind> {
        let host = host.to_ascii_lowercase();
        let host_port = format!("{host}:{port}");
        if let Some(kind) = self.allowed_git_hosts.get(&host_port) {
            return Some(*kind);
        }
        if port == 443 || self.allow_private_ips {
            return self.allowed_git_hosts.get(&host).copied();
        }
        None
    }

    /// Load optional operator-configured CA and host allowlists from the environment.
    pub fn from_env() -> Result<Self, ServerError> {
        let mut policy = Self::default();
        if let Some(path) = non_empty_env("GATEHOUSE_ASSET_CA_FILE") {
            let bytes = std::fs::read(&path).map_err(|_| ServerError::Invalid)?;
            if bytes.is_empty() || bytes.len() > MAX_CA_FILE_BYTES {
                return Err(ServerError::Invalid);
            }
            let pem = String::from_utf8(bytes).map_err(|_| ServerError::Invalid)?;
            gatehouse_wire::ensure_ca_pem(&pem).map_err(|_| ServerError::Invalid)?;
            policy.extra_ca_pem = Some(pem);
        }
        if let Some(raw) = non_empty_env("GATEHOUSE_ASSET_ALLOWED_HOSTS") {
            for entry in raw.split(',') {
                let normalized = normalize_host_entry(entry)?;
                policy.allowed_private_hosts.insert(normalized);
            }
        }
        if let Some(raw) = non_empty_env("GATEHOUSE_ASSET_GIT_HOSTS") {
            for entry in raw.split(',') {
                let entry = entry.trim();
                let (host, kind) = entry.split_once('=').ok_or(ServerError::Invalid)?;
                let normalized = normalize_host_entry(host)?;
                let kind = match kind.trim().to_ascii_lowercase().as_str() {
                    "forgejo" | "gitea" => GitHostKind::ForgejoGitea,
                    "gitlab" => GitHostKind::GitLab,
                    _ => return Err(ServerError::Invalid),
                };
                policy.allowed_git_hosts.insert(normalized, kind);
            }
        }
        Ok(policy)
    }
}

impl Gatehouse {
    #[must_use]
    pub fn with_remote_asset_policy(mut self, policy: RemoteAssetFetchPolicy) -> Self {
        self.remote_assets = policy;
        self
    }

    pub fn with_remote_assets_env(mut self) -> Result<Self, ServerError> {
        self.remote_assets = RemoteAssetFetchPolicy::from_env()?;
        Ok(self)
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn normalize_host_entry(raw: &str) -> Result<String, ServerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 260
        || trimmed.contains("://")
        || trimmed.contains('/')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(ServerError::Invalid);
    }
    let parsed =
        url::Url::parse(&format!("https://{trimmed}")).map_err(|_| ServerError::Invalid)?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
    {
        return Err(ServerError::Invalid);
    }
    let host = parsed
        .host_str()
        .ok_or(ServerError::Invalid)?
        .to_ascii_lowercase();
    Ok(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}
