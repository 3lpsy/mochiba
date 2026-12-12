use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use gatehouse_wire::SessionId;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{EgressError, TunnelFrame, tunnel};

/// Configuration for the stateless Tier 2 worker egress forwarder.
#[derive(Clone)]
pub struct ForwarderConfig {
    pub session_id: SessionId,
    pub bind_address: IpAddr,
    pub socks5_enabled: bool,
    pub ssh_agent_socket_path: Option<PathBuf>,
    pub proxy_auth_token: String,
}

impl std::fmt::Debug for ForwarderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForwarderConfig")
            .field("session_id", &self.session_id)
            .field("bind_address", &self.bind_address)
            .field("socks5_enabled", &self.socks5_enabled)
            .field("ssh_agent_socket_path", &self.ssh_agent_socket_path)
            .field("proxy_auth_token", &"<redacted>")
            .finish()
    }
}

/// Local listener endpoints exposed to the sandbox by `EgressTunnelForwarder`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwarderEndpoints {
    pub http_proxy_addr: SocketAddr,
    pub socks5_proxy_addr: Option<SocketAddr>,
    pub ssh_agent_socket_path: Option<PathBuf>,
}

/// Stateless worker-side forwarder that multiplexes sandbox traffic over `TunnelFrame`s.
#[derive(Debug)]
pub struct EgressTunnelForwarder {
    endpoints: ForwarderEndpoints,
    ssh_tunnel_addrs: Vec<(String, u16, SocketAddr)>,
    cancel: CancellationToken,
}

impl EgressTunnelForwarder {
    pub async fn start(
        config: ForwarderConfig,
        outgoing: mpsc::Sender<TunnelFrame>,
        incoming: mpsc::Receiver<TunnelFrame>,
    ) -> Result<Self, EgressError> {
        Self::start_with_ssh_tunnels(config, Vec::new(), outgoing, incoming).await
    }

    pub async fn start_with_ssh_tunnels(
        config: ForwarderConfig,
        ssh_tcp_targets: Vec<(String, u16)>,
        outgoing: mpsc::Sender<TunnelFrame>,
        incoming: mpsc::Receiver<TunnelFrame>,
    ) -> Result<Self, EgressError> {
        let (endpoints, ssh_tunnel_addrs, cancel) =
            tunnel::start_forwarder(config, ssh_tcp_targets, outgoing, incoming).await?;
        Ok(Self {
            endpoints,
            ssh_tunnel_addrs,
            cancel,
        })
    }

    pub fn endpoints(&self) -> &ForwarderEndpoints {
        &self.endpoints
    }

    pub fn ssh_tunnel_addrs(&self) -> &[(String, u16, SocketAddr)] {
        &self.ssh_tunnel_addrs
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

impl Drop for EgressTunnelForwarder {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
