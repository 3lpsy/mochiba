use crate::web_push::WebPushError;
use gatehouse_wire::MAX_PUSH_ENDPOINT_LEN;
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use url::{Host, Url};

const DNS_TIMEOUT: Duration = Duration::from_secs(3);

/// Validate a push service endpoint URL against HTTPS, length, port, and SSRF host rules.
pub fn validate_endpoint_url(raw: &str, allow_private_for_test: bool) -> Result<Url, WebPushError> {
    if raw.is_empty() || raw.len() > MAX_PUSH_ENDPOINT_LEN || raw.chars().any(char::is_control) {
        return Err(WebPushError::InvalidEndpoint);
    }
    let url = Url::parse(raw).map_err(|_| WebPushError::InvalidEndpoint)?;
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(WebPushError::InvalidEndpoint);
    }
    if allow_private_for_test {
        if !matches!(url.scheme(), "https" | "http") || !url.has_host() {
            return Err(WebPushError::InvalidEndpoint);
        }
        return Ok(url);
    }

    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return Err(WebPushError::InvalidEndpoint);
    }
    match url.host() {
        Some(Host::Ipv4(addr)) if is_public(IpAddr::V4(addr)) => Ok(url),
        Some(Host::Ipv6(addr)) if is_public(IpAddr::V6(addr)) => Ok(url),
        Some(Host::Domain(domain)) if is_public_domain(domain) => Ok(url),
        _ => Err(WebPushError::InvalidEndpoint),
    }
}

/// Resolve endpoint DNS with a 3s timeout and reject empty or non-public answers without building HTTP state.
pub async fn resolve_public_addrs(
    url: &Url,
    allow_private_for_test: bool,
) -> Result<Option<(String, Vec<SocketAddr>)>, WebPushError> {
    if allow_private_for_test {
        return Ok(None);
    }
    match url.host() {
        Some(Host::Ipv4(addr)) if is_public(IpAddr::V4(addr)) => Ok(None),
        Some(Host::Ipv6(addr)) if is_public(IpAddr::V6(addr)) => Ok(None),
        Some(Host::Domain(domain)) if is_public_domain(domain) => {
            let addrs: Vec<SocketAddr> =
                tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((domain, 443)))
                    .await
                    .map_err(|_| WebPushError::DnsTimeout)?
                    .map_err(|_| WebPushError::DnsFailed)?
                    .collect();
            ensure_all_public_addrs(&addrs)?;
            Ok(Some((domain.to_owned(), addrs)))
        }
        _ => Err(WebPushError::InvalidEndpoint),
    }
}

/// Reject empty or non-public resolved address lists.
pub fn ensure_all_public_addrs(addrs: &[SocketAddr]) -> Result<(), WebPushError> {
    if addrs.is_empty() || addrs.iter().any(|addr| !is_public(addr.ip())) {
        return Err(WebPushError::InvalidEndpoint);
    }
    Ok(())
}

/// Resolve DNS with a 3s timeout, reject non-public answers, and pin the resolved IPs on reqwest.
pub async fn resolve_and_pin_client(
    url: &Url,
    timeout: Duration,
    allow_private_for_test: bool,
) -> Result<reqwest::Client, WebPushError> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout);
    if let Some((domain, addrs)) = resolve_public_addrs(url, allow_private_for_test).await? {
        builder = builder.resolve_to_addrs(&domain, &addrs);
    }
    builder.build().map_err(|_| WebPushError::Client)
}

fn is_public_domain(domain: &str) -> bool {
    let lower = domain.to_ascii_lowercase();
    let trimmed = lower.strip_suffix('.').unwrap_or(&lower);
    let last_label = trimmed.rsplit('.').next().unwrap_or("");
    !trimmed.is_empty()
        && trimmed.contains('.')
        && !matches!(last_label, "localhost" | "local" | "internal")
        && !trimmed.starts_with('.')
        && !trimmed.contains("..")
}

/// Return true only for globally routable IPv4/IPv6 addresses (matching `mochiba-skills`).
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_unspecified()
                || v.is_multicast()
                || v.octets()[0] == 0
                || v.octets()[0] >= 240
                || (v.octets()[0] == 100 && (64..=127).contains(&v.octets()[1]))
                || (v.octets()[0] == 192 && v.octets()[1] == 0 && v.octets()[2] == 0)
                || (v.octets()[0] == 192 && v.octets()[1] == 88 && v.octets()[2] == 99)
                || (v.octets()[0] == 198 && matches!(v.octets()[1], 18 | 19)))
        }
        IpAddr::V6(v) => v.to_ipv4_mapped().map_or_else(
            || {
                (v.segments()[0] & 0xe000) == 0x2000
                    && !(v.segments()[0] == 0x2001
                        && (v.segments()[1] < 0x0200 || v.segments()[1] == 0x0db8))
                    && v.segments()[0] != 0x2002
            },
            |v| is_public(IpAddr::V4(v)),
        ),
    }
}
