use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{canonical_ip, is_public_ip};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::McpError;

/// Optional predicate checking whether a canonical public IP is allowed by session network policy.
pub type IpAllowCheck = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;

/// Injectable hostname resolver used by `PublicIpDnsResolver` for zero-TOCTOU SSRF validation.
#[async_trait]
pub trait DnsResolver: Send + Sync {
    async fn lookup_host(&self, host: &str) -> Result<Vec<IpAddr>, McpError>;
}

/// Production DNS resolver backed by `tokio::net::lookup_host`.
#[derive(Debug, Default)]
pub struct SystemDnsResolver;

#[async_trait]
impl DnsResolver for SystemDnsResolver {
    async fn lookup_host(&self, host: &str) -> Result<Vec<IpAddr>, McpError> {
        let addrs = tokio::net::lookup_host((host, 0))
            .await
            .map_err(|e| McpError::Upstream(format!("DNS resolution failed: {e}")))?;
        Ok(addrs.map(|addr| addr.ip()).collect())
    }
}

/// `reqwest::dns::Resolve` implementation that validates every resolved IP is public and permitted before dialing.
pub struct PublicIpDnsResolver {
    inner: Arc<dyn DnsResolver>,
    ip_check: Option<IpAllowCheck>,
}

impl PublicIpDnsResolver {
    pub fn new(inner: Arc<dyn DnsResolver>) -> Self {
        Self {
            inner,
            ip_check: None,
        }
    }

    pub fn with_ip_check(inner: Arc<dyn DnsResolver>, ip_check: Option<IpAllowCheck>) -> Self {
        Self { inner, ip_check }
    }

    pub fn system() -> Self {
        Self::new(Arc::new(SystemDnsResolver))
    }

    /// Resolves `host` and fails closed if empty, non-public, or denied by the IP policy filter.
    pub async fn resolve_public_ips(&self, host: &str) -> Result<Vec<SocketAddr>, McpError> {
        let normalized = host.trim_end_matches('.').to_ascii_lowercase();
        let is_blocked_host = normalized.is_empty()
            || normalized == "localhost"
            || normalized
                .rsplit_once('.')
                .is_some_and(|(_, tld)| matches!(tld, "localhost" | "local" | "internal"));
        if is_blocked_host {
            return Err(McpError::Invalid(
                "external MCP host is a blocked internal hostname".into(),
            ));
        }
        let ips = self.inner.lookup_host(&normalized).await?;
        if ips.is_empty() {
            return Err(McpError::Upstream(
                "DNS lookup returned no addresses".into(),
            ));
        }
        let mut validated = Vec::with_capacity(ips.len());
        for ip in ips {
            let canonical = canonical_ip(ip);
            if !is_public_ip(canonical) {
                return Err(McpError::Invalid(
                    "external MCP host resolved to a non-public IP address".into(),
                ));
            }
            if let Some(check) = &self.ip_check
                && !check(canonical)
            {
                return Err(McpError::Invalid(
                    "external MCP host resolved to an IP denied by network policy".into(),
                ));
            }
            validated.push(SocketAddr::new(canonical, 0));
        }
        Ok(validated)
    }
}

impl Resolve for PublicIpDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let inner = Arc::clone(&self.inner);
        let ip_check = self.ip_check.clone();
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let resolver = PublicIpDnsResolver::with_ip_check(inner, ip_check);
            let addrs = resolver.resolve_public_ips(&host).await.map_err(|err| {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    err.to_string(),
                )) as Box<dyn std::error::Error + Send + Sync>
            })?;
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Builds a bounded request/response HTTPS client with redirects disabled and zero-TOCTOU DNS pinning.
pub fn build_safe_http_client(
    timeout: Duration,
    resolver: Arc<dyn DnsResolver>,
) -> Result<reqwest::Client, McpError> {
    build_safe_http_client_with_ip_check(timeout, resolver, None)
}

/// Builds a bounded HTTPS client enforcing both public-IP SSRF checks and optional network-policy IP deny checks.
pub fn build_safe_http_client_with_ip_check(
    timeout: Duration,
    resolver: Arc<dyn DnsResolver>,
    ip_check: Option<IpAllowCheck>,
) -> Result<reqwest::Client, McpError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicIpDnsResolver::with_ip_check(
            resolver, ip_check,
        )))
        .connect_timeout(timeout.min(Duration::from_secs(15)))
        .timeout(timeout)
        .build()
        .map_err(|e| McpError::Upstream(format!("could not build MCP HTTP client: {e}")))
}

/// Builds an HTTPS client for long-lived SSE streams without a whole-body lifetime timeout.
pub fn build_safe_sse_client(
    connect_timeout: Duration,
    resolver: Arc<dyn DnsResolver>,
    ip_check: Option<IpAllowCheck>,
) -> Result<reqwest::Client, McpError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicIpDnsResolver::with_ip_check(
            resolver, ip_check,
        )))
        .connect_timeout(connect_timeout.min(Duration::from_secs(15)))
        .build()
        .map_err(|e| McpError::Upstream(format!("could not build MCP SSE client: {e}")))
}
