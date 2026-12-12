use std::net::IpAddr;

use url::{Host, Url};

use crate::ValidationErrors;
use crate::mcp_servers::MAX_MCP_URL_BYTES;

/// Maps IPv4-mapped IPv6 addresses to IPv4 so IP checks handle both forms uniformly.
pub fn canonical_ip(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        other @ IpAddr::V4(_) => other,
    }
}

/// Returns whether `address` is a globally routable public IP (blocking private, loopback, metadata, CGNAT, and special-use ranges).
pub fn is_public_ip(address: IpAddr) -> bool {
    match canonical_ip(address) {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_documentation()
                && a != 0
                && a < 240
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && b == 0)
        }
        IpAddr::V6(v6) => {
            // Only global-unicast 2000::/3; exclude documentation and transition mechanisms.
            let segments = v6.segments();
            (segments[0] & 0xe000) == 0x2000
                && !(segments[0] == 0x2001 && (segments[1] < 0x200 || segments[1] == 0xdb8))
                && segments[0] != 0x2002
                && v6.to_ipv4_mapped().is_none()
        }
    }
}

/// Validates an external MCP HTTPS URL against SSRF, credential-in-URL, and internal-host patterns.
pub fn ensure_external_mcp_url_safe(raw: &str) -> Result<Url, ValidationErrors> {
    if raw.is_empty() || raw.len() > MAX_MCP_URL_BYTES || raw.chars().any(char::is_control) {
        return Err(ValidationErrors::one(
            "url",
            "invalid",
            "must be a bounded printable HTTPS URL",
        ));
    }
    let parsed = Url::parse(raw)
        .map_err(|_| ValidationErrors::one("url", "invalid", "must be a valid HTTPS URL"))?;
    if parsed.scheme() != "https" {
        return Err(ValidationErrors::one(
            "url",
            "insecure_scheme",
            "external MCP URLs must use HTTPS",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ValidationErrors::one(
            "url",
            "embedded_credentials",
            "must not embed credentials in URL",
        ));
    }
    if parsed.fragment().is_some() {
        return Err(ValidationErrors::one(
            "url",
            "invalid",
            "must not contain a URL fragment",
        ));
    }
    let Some(host) = parsed.host() else {
        return Err(ValidationErrors::one(
            "url",
            "missing_host",
            "must include a host",
        ));
    };
    match host {
        Host::Ipv4(v4) => {
            if !is_public_ip(IpAddr::V4(v4)) {
                return Err(ValidationErrors::one(
                    "url",
                    "private_ip",
                    "must target a public IP address",
                ));
            }
        }
        Host::Ipv6(v6) => {
            if !is_public_ip(IpAddr::V6(v6)) {
                return Err(ValidationErrors::one(
                    "url",
                    "private_ip",
                    "must target a public IP address",
                ));
            }
        }
        Host::Domain(domain) => {
            if domain.is_empty()
                || domain.starts_with('.')
                || domain.ends_with('.')
                || domain.contains("..")
            {
                return Err(ValidationErrors::one(
                    "url",
                    "invalid_host",
                    "must use a canonical hostname without trailing dots",
                ));
            }
            let normalized = domain.to_ascii_lowercase();
            if is_blocked_internal_hostname(&normalized)
                || normalized
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| !is_public_ip(ip))
            {
                return Err(ValidationErrors::one(
                    "url",
                    "private_host",
                    "must not target localhost or internal hostnames",
                ));
            }
        }
    }
    Ok(parsed)
}

fn is_blocked_internal_hostname(host: &str) -> bool {
    host == "localhost"
        || host
            .rsplit_once('.')
            .is_some_and(|(_, tld)| matches!(tld, "localhost" | "local" | "internal"))
}
