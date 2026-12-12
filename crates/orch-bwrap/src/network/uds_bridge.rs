use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use orch_runtime::{NetworkIsolationSpec, ProcessEndpoint, PublishedPort, RuntimeError};
use tokio::net::{TcpListener, TcpStream, UnixListener};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::uds_safe::{
    connect_uds_no_follow, create_bridge_mountpoint, create_private_dir, ensure_sun_len,
    open_dir_no_follow,
};

const SANDBOX_EGRESS_DIR: &str = "/run/mochiba-egress";
const SANDBOX_INBOUND_DIR: &str = "/run/mochiba-in";

/// Host-side UDS bridge: read-only outbound egress sockets plus symlink-safe inbound forwarding (`OpenCode`).
pub(crate) struct UdsEgressBridge {
    host_socket_dir: PathBuf,
    host_inbound_dir: Option<PathBuf>,
    outbound_mappings: Vec<String>,
    inbound_mappings: Vec<String>,
    endpoints: Vec<ProcessEndpoint>,
    socket_paths: Vec<PathBuf>,
    cancel: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
}

impl UdsEgressBridge {
    pub(crate) async fn start(
        sandbox_state_dir: &Path,
        isolation: &NetworkIsolationSpec,
        published_ports: &[PublishedPort],
    ) -> Result<Self, RuntimeError> {
        let host_socket_dir = sandbox_state_dir.join("p");
        create_private_dir(&host_socket_dir, "create bubblewrap UDS bridge directory")?;
        create_bridge_mountpoint(&host_socket_dir)?;

        let targets = collect_loopback_egress_targets(isolation)?;
        let (host_inbound_dir, inbound_dir_fd) = if published_ports.is_empty() {
            (None, None)
        } else {
            let dir = sandbox_state_dir.join("i");
            create_private_dir(&dir, "create bubblewrap inbound UDS directory")?;
            let fd = open_dir_no_follow(&dir)?;
            (Some(dir), Some(Arc::new(fd)))
        };

        // Construct Self BEFORE spawning tasks so Drop cancels/aborts everything on any early error.
        let mut bridge = Self {
            host_socket_dir,
            host_inbound_dir,
            outbound_mappings: Vec::with_capacity(targets.len()),
            inbound_mappings: Vec::with_capacity(published_ports.len()),
            endpoints: Vec::with_capacity(published_ports.len()),
            socket_paths: Vec::with_capacity(targets.len() + published_ports.len()),
            cancel: CancellationToken::new(),
            tasks: Vec::with_capacity(targets.len() + published_ports.len()),
        };

        for (idx, target) in targets.into_iter().enumerate() {
            let sock_name = format!("{idx}.sock");
            let sock_path = bridge.host_socket_dir.join(&sock_name);
            ensure_sun_len(&sock_path)?;
            let listener = UnixListener::bind(&sock_path)
                .map_err(|e| RuntimeError::io("bind egress UDS bridge socket", e))?;
            bridge.socket_paths.push(sock_path.clone());
            std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| RuntimeError::io("chmod egress UDS bridge socket", e))?;

            let token = bridge.cancel.clone();
            bridge.tasks.push(tokio::spawn(async move {
                run_outbound_uds_loop(listener, target, token).await;
            }));
            bridge
                .outbound_mappings
                .push(format!("{target}={SANDBOX_EGRESS_DIR}/{sock_name}"));
        }

        if let (Some(in_dir), Some(dir_fd)) = (&bridge.host_inbound_dir, inbound_dir_fd) {
            for (idx, port) in published_ports.iter().enumerate() {
                let sock_name = format!("in-{idx}.sock");
                let sock_path = in_dir.join(&sock_name);
                ensure_sun_len(&sock_path)?;
                let tcp_listener =
                    TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                        .await
                        .map_err(|e| RuntimeError::io("bind host loopback reverse port", e))?;
                let host_addr = tcp_listener
                    .local_addr()
                    .map_err(|e| RuntimeError::io("inspect host loopback reverse port", e))?;

                let token = bridge.cancel.clone();
                let fd_clone = Arc::clone(&dir_fd);
                let name_clone = sock_name.clone();
                bridge.tasks.push(tokio::spawn(async move {
                    run_inbound_tcp_loop(tcp_listener, fd_clone, name_clone, token).await;
                }));
                bridge.inbound_mappings.push(format!(
                    "{SANDBOX_INBOUND_DIR}/{sock_name}=127.0.0.1:{}",
                    port.container_port
                ));
                bridge.endpoints.push(ProcessEndpoint {
                    name: port.name.clone(),
                    address: host_addr,
                });
                bridge.socket_paths.push(sock_path);
            }
        }

        Ok(bridge)
    }

    pub(crate) fn host_socket_dir(&self) -> &Path {
        &self.host_socket_dir
    }
    pub(crate) fn host_inbound_dir(&self) -> Option<&Path> {
        self.host_inbound_dir.as_deref()
    }
    pub(crate) fn outbound_mappings(&self) -> &[String] {
        &self.outbound_mappings
    }
    pub(crate) fn inbound_mappings(&self) -> &[String] {
        &self.inbound_mappings
    }
    pub(crate) fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    pub(crate) fn shutdown(&mut self) {
        self.cancel.cancel();
        for task in self.tasks.drain(..) {
            task.abort();
        }
        for path in &self.socket_paths {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for UdsEgressBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn collect_loopback_egress_targets(
    isolation: &NetworkIsolationSpec,
) -> Result<Vec<SocketAddr>, RuntimeError> {
    let mut seen = BTreeSet::new();
    let mut targets = Vec::with_capacity(1 + isolation.extra_allowed_tcp.len());
    for addr in
        std::iter::once(isolation.proxy_address).chain(isolation.extra_allowed_tcp.iter().copied())
    {
        if !addr.ip().is_loopback() {
            return Err(RuntimeError::invalid(
                "network_isolation",
                "bubblewrap UDS egress bridge requires loopback proxy addresses",
            ));
        }
        if seen.insert(addr) {
            targets.push(addr);
        }
    }
    Ok(targets)
}

async fn run_outbound_uds_loop(
    listener: UnixListener,
    target: SocketAddr,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((mut uds, _)) = accepted else { break };
                let conn_cancel = cancel.clone();
                tokio::spawn(async move {
                    let Ok(mut tcp) = TcpStream::connect(target).await else { return };
                    let _ = tcp.set_nodelay(true);
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        _ = tokio::io::copy_bidirectional(&mut uds, &mut tcp) => {}
                    }
                });
            }
        }
    }
}

async fn run_inbound_tcp_loop(
    listener: TcpListener,
    dir_fd: Arc<OwnedFd>,
    sock_name: String,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((mut tcp, _)) = accepted else { break };
                let _ = tcp.set_nodelay(true);
                let fd = Arc::clone(&dir_fd);
                let name = sock_name.clone();
                let conn_cancel = cancel.clone();
                tokio::spawn(async move {
                    let Ok(mut uds) = connect_uds_no_follow(&fd, &name).await else { return };
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        _ = tokio::io::copy_bidirectional(&mut tcp, &mut uds) => {}
                    }
                });
            }
        }
    }
}
