use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use gatehouse_wire::ServiceProtocol;
use nix::ifaddrs::getifaddrs;

use crate::EgressError;
use crate::policy::{CompiledEgressPolicy, is_explicit_ip_literal_rule, is_unconstrained_ip_allow};

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESOLVED_IPS: usize = 64;
const HOST_IPS_CACHE_TTL: Duration = Duration::from_secs(5);

/// DNS resolver boundary used by the egress engine for pinned-IP dialing.
#[async_trait]
pub trait EgressResolver: Send + Sync {
    async fn resolve_host(&self, host: &str) -> Result<Vec<IpAddr>, EgressError>;
}

/// System DNS resolver with 5s cached host-interface IP exclusion via safe `getifaddrs`.
pub struct SystemEgressResolver {
    host_ips_cache: Mutex<Option<(Instant, BTreeSet<IpAddr>)>>,
}

impl Default for SystemEgressResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemEgressResolver {
    pub fn new() -> Self {
        Self {
            host_ips_cache: Mutex::new(None),
        }
    }

    /// Returns canonical local host interface IPs (5s TTL, fail-closed on enumeration error).
    pub fn host_interface_ips(&self) -> Result<BTreeSet<IpAddr>, EgressError> {
        let mut guard = self
            .host_ips_cache
            .lock()
            .map_err(|_| EgressError::Upstream("host IP cache lock poisoned".into()))?;
        if let Some((captured_at, cached)) = guard.as_ref()
            && captured_at.elapsed() < HOST_IPS_CACHE_TTL
        {
            return Ok(cached.clone());
        }
        let fresh = enumerate_host_ips()?;
        *guard = Some((Instant::now(), fresh.clone()));
        Ok(fresh)
    }
}

#[async_trait]
impl EgressResolver for SystemEgressResolver {
    async fn resolve_host(&self, host: &str) -> Result<Vec<IpAddr>, EgressError> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![canonical_ip(ip)]);
        }
        let lookup = tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((host, 0)))
            .await
            .map_err(|_| EgressError::Upstream(format!("DNS resolution timed out for {host}")))?
            .map_err(|err| {
                EgressError::Upstream(format!("DNS resolution failed for {host}: {err}"))
            })?;
        let mut unique = BTreeSet::new();
        let mut ordered = Vec::new();
        for addr in lookup {
            let ip = canonical_ip(addr.ip());
            if unique.insert(ip) {
                ordered.push(ip);
                if ordered.len() >= MAX_RESOLVED_IPS {
                    break;
                }
            }
        }
        if ordered.is_empty() {
            return Err(EgressError::Upstream(format!("no DNS answers for {host}")));
        }
        Ok(ordered)
    }
}

/// Resolves and pins destination `SocketAddr`s, excluding local host interface IPs unless allowed.
pub async fn resolve_and_pin(
    resolver: &dyn EgressResolver,
    policy: &CompiledEgressPolicy,
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
    host_ips: &BTreeSet<IpAddr>,
) -> Result<(Vec<IpAddr>, Vec<SocketAddr>), EgressError> {
    // IP literals never perform DNS lookups so custom resolvers cannot redirect literal targets.
    let raw_ips = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![canonical_ip(ip)]
    } else {
        resolver.resolve_host(host).await?
    };
    if raw_ips.is_empty() || raw_ips.len() > MAX_RESOLVED_IPS {
        return Err(EgressError::Denied("invalid DNS answer count".into()));
    }
    let mut canonical_ips = Vec::with_capacity(raw_ips.len());
    let mut pinned = Vec::with_capacity(raw_ips.len());
    for ip in raw_ips {
        let canon = canonical_ip(ip);
        if host_ips.contains(&canon)
            && !is_explicitly_allowed_host_ip(policy, host, canon, port, protocol)
        {
            return Err(EgressError::Denied(
                "destination resolved to a local host interface IP".into(),
            ));
        }
        canonical_ips.push(canon);
        pinned.push(SocketAddr::new(canon, port));
    }
    Ok((canonical_ips, pinned))
}

/// Enumerates local interface IPs safely via `nix::ifaddrs::getifaddrs` (no unsafe code).
pub fn enumerate_host_ips() -> Result<BTreeSet<IpAddr>, EgressError> {
    let addrs = getifaddrs().map_err(|err| {
        EgressError::Upstream(format!("host interface enumeration failed: {err}"))
    })?;
    let mut set = BTreeSet::new();
    for ifaddr in addrs {
        let Some(storage) = ifaddr.address else {
            continue;
        };
        if let Some(v4) = storage.as_sockaddr_in() {
            set.insert(canonical_ip(IpAddr::V4(v4.ip())));
        } else if let Some(v6) = storage.as_sockaddr_in6() {
            set.insert(canonical_ip(IpAddr::V6(v6.ip())));
        }
    }
    Ok(set)
}

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 @ IpAddr::V4(_) => v4,
    }
}

fn is_explicitly_allowed_host_ip(
    policy: &CompiledEgressPolicy,
    host: &str,
    ip: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    // Only IP-literal requests may match scoped/Prompt/Inject IP rules; hostnames need unconstrained allow.
    if host
        .parse::<IpAddr>()
        .is_ok_and(|lit| canonical_ip(lit) == ip)
    {
        is_explicit_ip_literal_rule(policy.policy(), ip, port, protocol)
    } else {
        is_unconstrained_ip_allow(policy.policy(), ip, port, protocol)
    }
}
