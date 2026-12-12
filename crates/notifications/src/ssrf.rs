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
pub struct NotificationHttpPolicy {
    pub allow_private_ips: bool,
    pub allow_insecure_http: bool,
    pub allowed_private_hosts: BTreeSet<String>,
    pub extra_ca_pem: Option<Vec<u8>>,
    pub dns_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for NotificationHttpPolicy {
    fn default() -> Self {
        Self {
            allow_private_ips: false,
            allow_insecure_http: false,
            allowed_private_hosts: BTreeSet::new(),
            extra_ca_pem: None,
            dns_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(5),
        }
    }
}

impl NotificationHttpPolicy {
    /// Loads allowed private hosts from `allowlist_var` and optional CA PEM from `GATEHOUSE_ASSET_CA_FILE`.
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
                    return Err(Error::Invalid);
                }
                policy.allowed_private_hosts.insert(normalized);
            }
        }
        if let Ok(path) = std::env::var("GATEHOUSE_ASSET_CA_FILE") {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                let path = Path::new(trimmed);
                if !path.is_absolute() {
                    return Err(Error::Invalid);
                }
                let data = std::fs::read_to_string(path).map_err(|_| Error::Invalid)?;
                gatehouse_wire::ensure_ca_pem(&data).map_err(|_| Error::Invalid)?;
                policy.extra_ca_pem = Some(data.into_bytes());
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
            request_timeout: Duration::from_secs(5),
        }
    }

    #[must_use]
    pub fn with_extra_ca_pem(mut self, pem: Vec<u8>) -> Self {
        self.extra_ca_pem = Some(pem);
        self
    }

    fn is_host_allowlisted(&self, host: &str, port: Option<u16>) -> bool {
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

/// Save-time URL validation enforcing HTTPS-only, standard port, and non-private literal hosts.
pub fn validate_destination_url(url: &Url, policy: &NotificationHttpPolicy) -> Result<(), Error> {
    let scheme_ok =
        url.scheme() == "https" || (policy.allow_insecure_http && url.scheme() == "http");
    if !scheme_ok
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return Err(Error::Invalid);
    }
    let host_str = url.host_str().ok_or(Error::Invalid)?;
    let port = url.port_or_known_default().ok_or(Error::Invalid)?;
    let allowlisted = policy.allow_private_ips || policy.is_host_allowlisted(host_str, Some(port));
    let default_port = if url.scheme() == "http" { 80 } else { 443 };
    if port != default_port && !allowlisted {
        return Err(Error::Invalid);
    }
    if !allowlisted {
        match url.host() {
            Some(Host::Ipv4(ip)) if !is_public_ip(IpAddr::V4(ip)) => return Err(Error::Invalid),
            Some(Host::Ipv6(ip)) if !is_public_ip(IpAddr::V6(ip)) => return Err(Error::Invalid),
            Some(Host::Domain(domain)) if is_private_domain(domain) => return Err(Error::Invalid),
            _ => {}
        }
    }
    Ok(())
}

/// Delivery-time DNS-pinned client with redirects disabled, proxy bypassed, and public-IP enforcement.
pub async fn build_pinned_client(
    policy: &NotificationHttpPolicy,
    url: &Url,
) -> Result<reqwest::Client, Error> {
    validate_destination_url(url, policy)?;
    let host = url.host_str().ok_or(Error::Invalid)?;
    let port = url.port_or_known_default().ok_or(Error::Invalid)?;
    let allowlisted = policy.allow_private_ips || policy.is_host_allowlisted(host, Some(port));
    let addrs: Vec<SocketAddr> = match url.host() {
        Some(Host::Ipv4(ip)) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
        Some(Host::Ipv6(ip)) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
        _ => tokio::time::timeout(policy.dns_timeout, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| Error::Delivery)?
            .map_err(|_| Error::Delivery)?
            .collect(),
    };
    if addrs.is_empty() {
        return Err(Error::Delivery);
    }
    if !allowlisted && !addrs.iter().all(|addr| is_public_ip(addr.ip())) {
        return Err(Error::Delivery);
    }
    let clean_host = host.trim_matches(|c| c == '[' || c == ']');
    let mut builder = reqwest::Client::builder()
        .resolve_to_addrs(clean_host, &addrs)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(policy.request_timeout)
        .user_agent("mochiba");
    if let Some(pem) = &policy.extra_ca_pem {
        let certs = reqwest::Certificate::from_pem_bundle(pem).map_err(|_| Error::Invalid)?;
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder.build().map_err(|_| Error::Delivery)
}
