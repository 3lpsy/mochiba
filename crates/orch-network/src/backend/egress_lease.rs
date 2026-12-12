use std::net::SocketAddr;
use std::path::Path;

use gatehouse_wire::ResolvedEgressBinding;
use mochiba_egress_engine::{EgressTunnelForwarder, GitSshTunnelBinding, LocalEgressListeners};
use orch_runtime::BackendKind;

use super::policy_spec::PolicyIsolationOptions;

/// Active local or tunneled egress listeners owned by an `EgressProxyBackend`.
pub enum EgressProxyLease {
    Tier1 {
        listeners: LocalEgressListeners,
        username: String,
        password: String,
    },
    Tier2 {
        forwarder: EgressTunnelForwarder,
        auth_token: String,
    },
}

impl EgressProxyLease {
    pub fn http_addr(&self) -> SocketAddr {
        match self {
            Self::Tier1 { listeners, .. } => listeners.http_proxy_addr,
            Self::Tier2 { forwarder, .. } => forwarder.endpoints().http_proxy_addr,
        }
    }

    pub fn socks5_addr(&self) -> Option<SocketAddr> {
        match self {
            Self::Tier1 { listeners, .. } => listeners.socks5_proxy_addr,
            Self::Tier2 { forwarder, .. } => forwarder.endpoints().socks5_proxy_addr,
        }
    }

    pub fn ssh_agent_socket(&self) -> Option<&Path> {
        match self {
            Self::Tier1 { listeners, .. } => listeners.ssh_agent_socket_path.as_deref(),
            Self::Tier2 { forwarder, .. } => forwarder.endpoints().ssh_agent_socket_path.as_deref(),
        }
    }

    pub fn ssh_tunnel_addrs(&self) -> &[(String, u16, SocketAddr)] {
        match self {
            Self::Tier1 { listeners, .. } => &listeners.ssh_tunnel_addrs,
            Self::Tier2 { forwarder, .. } => forwarder.ssh_tunnel_addrs(),
        }
    }

    pub(super) fn http_proxy_url(&self) -> String {
        match self {
            Self::Tier1 {
                listeners,
                username,
                password,
            } => format!("http://{username}:{password}@{}", listeners.http_proxy_addr),
            Self::Tier2 {
                forwarder,
                auth_token,
            } => format!(
                "http://{auth_token}@{}",
                forwarder.endpoints().http_proxy_addr
            ),
        }
    }

    pub(super) fn socks5_proxy_url(&self) -> Option<String> {
        match self {
            Self::Tier1 {
                listeners,
                username,
                password,
            } => listeners
                .socks5_proxy_addr
                .map(|addr| format!("socks5h://{username}:{password}@{addr}")),
            Self::Tier2 {
                forwarder,
                auth_token,
            } => forwarder
                .endpoints()
                .socks5_proxy_addr
                .map(|addr| format!("socks5h://{auth_token}@{addr}")),
        }
    }

    pub(super) fn is_tier2(&self) -> bool {
        matches!(self, Self::Tier2 { .. })
    }
}

/// Configuration for `EgressProxyBackend` placeholder, CA, and Git SSH projection.
#[derive(Debug, Clone, Default)]
pub struct EgressBackendOptions {
    pub isolation: PolicyIsolationOptions,
    pub bindings: Vec<ResolvedEgressBinding>,
    pub git_ssh_bindings: Vec<GitSshTunnelBinding>,
    pub is_aws_sigv4_active: bool,
    pub is_egress_injection_active: bool,
    pub is_service_tunnels_enabled: bool,
}

pub fn is_ssh_socket_reachable(kind: BackendKind) -> bool {
    matches!(
        kind,
        BackendKind::Local | BackendKind::Docker | BackendKind::Podman | BackendKind::Bwrap
    )
}
