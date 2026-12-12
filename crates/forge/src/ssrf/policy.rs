use crate::Error;
use gatehouse_wire::{is_private_domain, is_public_ip};
use std::{
    collections::BTreeSet,
    net::{IpAddr, SocketAddr},
    path::Path,
    time::Duration,
};
use url::{Host, Url};

#[derive(Debug, Clone)]
pub struct OutboundHttpPolicy {
    pub allow_private_ips: bool,
    pub allow_insecure_http: bool,
    pub allowed_private_hosts: BTreeSet<String>,
    pub extra_ca_pem: Option<Vec<u8>>,
    pub dns_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for OutboundHttpPolicy {
    fn default() -> Self {
        Self {
            allow_private_ips: false,
            allow_insecure_http: false,
            allowed_private_hosts: BTreeSet::new(),
            extra_ca_pem: None,
            dns_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(15),
        }
    }
}

impl OutboundHttpPolicy {
    /// Loads allowed private hostnames from `allowlist_var` and optional CA PEM from `GATEHOUSE_ASSET_CA_FILE`.
    pub fn from_env(allowlist_var: &str) -> Result<Self, Error> {
        let mut policy = Self::default();
        if let Ok(raw) = std::env::var(allowlist_var) {
            for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let normalized = entry.trim_end_matches('.').to_ascii_lowercase();
                if normalized.is_empty()
                    || normalized.len() > 253
                    || !normalized
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
                {
                    return Err(Error::Configuration);
                }
                policy.allowed_private_hosts.insert(normalized);
            }
        }
        if let Ok(path) = std::env::var("GATEHOUSE_ASSET_CA_FILE") {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                let pem = read_ca_pem(Path::new(trimmed))?;
                policy.extra_ca_pem = Some(pem);
            }
        }
        Ok(policy)
    }

    /// Permissive loopback policy intended only for local integration tests.
    pub fn for_local_http_test() -> Self {
        Self {
            allow_private_ips: true,
            allow_insecure_http: true,
            allowed_private_hosts: ["127.0.0.1", "localhost", "::1"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            extra_ca_pem: None,
            dns_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(15),
        }
    }

    #[must_use]
    pub fn with_extra_ca_pem(mut self, pem: Vec<u8>) -> Self {
        self.extra_ca_pem = Some(pem);
        self
    }

    pub(crate) fn is_host_allowlisted(&self, host: &str, port: Option<u16>) -> bool {
        let lower = host
            .trim_matches(|c| c == '[' || c == ']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if self.allowed_private_hosts.contains(&lower) {
            return true;
        }
        if let Some(p) = port {
            return self.allowed_private_hosts.contains(&format!("{lower}:{p}"));
        }
        false
    }
}

fn read_ca_pem(path: &Path) -> Result<Vec<u8>, Error> {
    if !path.is_absolute() {
        return Err(Error::Configuration);
    }
    let data = std::fs::read_to_string(path).map_err(|_| Error::Configuration)?;
    gatehouse_wire::ensure_ca_pem(&data).map_err(|_| Error::Configuration)?;
    Ok(data.into_bytes())
}

/// Save-time URL validation enforcing HTTPS-only, standard port, and non-private literal hosts.
pub fn validate_https_url(url: &Url, policy: &OutboundHttpPolicy) -> Result<(), Error> {
    let scheme_ok =
        url.scheme() == "https" || (policy.allow_insecure_http && url.scheme() == "http");
    if !scheme_ok
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(Error::Configuration);
    }
    let host_str = url.host_str().ok_or(Error::Configuration)?;
    let port = url.port_or_known_default().ok_or(Error::Configuration)?;
    let allowlisted = policy.allow_private_ips || policy.is_host_allowlisted(host_str, Some(port));
    let default_port = if url.scheme() == "http" { 80 } else { 443 };
    if port != default_port && !allowlisted {
        return Err(Error::Configuration);
    }
    if !allowlisted {
        match url.host() {
            Some(Host::Ipv4(ip)) if !is_public_ip(IpAddr::V4(ip)) => {
                return Err(Error::Configuration);
            }
            Some(Host::Ipv6(ip)) if !is_public_ip(IpAddr::V6(ip)) => {
                return Err(Error::Configuration);
            }
            Some(Host::Domain(domain)) if is_private_domain(domain) => {
                return Err(Error::Configuration);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Call-time DNS resolution enforcing public-IP checks on every resolved socket address.
pub async fn resolve_and_validate_addrs(
    url: &Url,
    policy: &OutboundHttpPolicy,
) -> Result<Vec<SocketAddr>, Error> {
    validate_https_url(url, policy)?;
    let host = url.host_str().ok_or(Error::Configuration)?;
    let port = url.port_or_known_default().ok_or(Error::Configuration)?;
    let allowlisted = policy.allow_private_ips || policy.is_host_allowlisted(host, Some(port));
    let addrs: Vec<SocketAddr> = match url.host() {
        Some(Host::Ipv4(ip)) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
        Some(Host::Ipv6(ip)) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
        _ => tokio::time::timeout(policy.dns_timeout, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::Unavailable)?
            .collect(),
    };
    if addrs.is_empty() {
        return Err(Error::Unavailable);
    }
    if !allowlisted && !addrs.iter().all(|addr| is_public_ip(addr.ip())) {
        return Err(Error::Denied);
    }
    Ok(addrs)
}

/// Builds a DNS-pinned `reqwest::Client` with redirects disabled and proxy bypassed.
pub async fn build_pinned_client(
    policy: &OutboundHttpPolicy,
    url: &Url,
) -> Result<reqwest::Client, Error> {
    let addrs = resolve_and_validate_addrs(url, policy).await?;
    let host = url
        .host_str()
        .ok_or(Error::Configuration)?
        .trim_matches(|c| c == '[' || c == ']');
    let mut builder = reqwest::Client::builder()
        .resolve_to_addrs(host, &addrs)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(policy.request_timeout)
        .user_agent("mochiba");
    if let Some(pem) = &policy.extra_ca_pem {
        let certs = reqwest::Certificate::from_pem_bundle(pem).map_err(|_| Error::Configuration)?;
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder.build().map_err(|_| Error::Unavailable)
}
