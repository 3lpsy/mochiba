use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::net::{TcpListener, UnixListener};
use tokio_util::sync::CancellationToken;

use crate::http::serve_proxy_connection;
use crate::local_listeners_ssh::serve_local_ssh_tcp;
use crate::resolver::{EgressResolver, SystemEgressResolver};
use crate::socks5::serve_socks5_connection;
use crate::ssh::serve_ssh_agent_connection;
use crate::{EgressEngine, EgressError, EgressSessionContext};

/// Configuration for Tier 1 local orchestrator egress listeners.
#[derive(Clone)]
pub struct LocalListenerConfig {
    pub bind_address: IpAddr,
    pub proxy_username: String,
    pub proxy_password: String,
    pub socks5_enabled: bool,
    pub ssh_agent_socket_path: Option<PathBuf>,
    pub ssh_tcp_targets: Vec<(String, u16)>,
}

impl std::fmt::Debug for LocalListenerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalListenerConfig")
            .field("bind_address", &self.bind_address)
            .field("proxy_username", &self.proxy_username)
            .field("proxy_password", &"<redacted>")
            .field("socks5_enabled", &self.socks5_enabled)
            .field("ssh_agent_socket_path", &self.ssh_agent_socket_path)
            .field("ssh_tcp_targets", &self.ssh_tcp_targets)
            .finish()
    }
}

/// Active local listeners bound by `EgressEngine` for a Tier 1 session.
#[derive(Debug)]
pub struct LocalEgressListeners {
    pub http_proxy_addr: SocketAddr,
    pub socks5_proxy_addr: Option<SocketAddr>,
    pub ssh_agent_socket_path: Option<PathBuf>,
    pub ssh_tunnel_addrs: Vec<(String, u16, SocketAddr)>,
    cancel: CancellationToken,
}

impl LocalEgressListeners {
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

impl Drop for LocalEgressListeners {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) fn ensure_valid_bind_address(addr: IpAddr) -> Result<(), EgressError> {
    if addr.is_unspecified() || addr.is_multicast() {
        return Err(EgressError::InvalidPolicy(format!(
            "refusing to bind egress listener to unspecified or multicast address {addr}"
        )));
    }
    Ok(())
}

pub(crate) fn bind_hardened_unix_socket(sock_path: &Path) -> Result<UnixListener, EgressError> {
    if let Some(parent) = sock_path.parent() {
        std::fs::create_dir_all(parent)?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    remove_socket_safely(sock_path);
    let listener = UnixListener::bind(sock_path)?;
    let _ = std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600));
    Ok(listener)
}

pub(crate) fn remove_socket_safely(sock_path: &Path) {
    // Verify parent is not a symlink and target is actually a socket before unlinking.
    if let Some(parent) = sock_path.parent()
        && let Ok(pm) = std::fs::symlink_metadata(parent)
        && pm.file_type().is_symlink()
    {
        return;
    }
    if let Ok(meta) = std::fs::symlink_metadata(sock_path)
        && meta.file_type().is_socket()
    {
        let _ = std::fs::remove_file(sock_path);
    }
}

fn current_host_ips(
    fixed: Option<&Arc<BTreeSet<IpAddr>>>,
    sys: &SystemEgressResolver,
) -> Result<Arc<BTreeSet<IpAddr>>, EgressError> {
    match fixed {
        Some(ips) => Ok(Arc::clone(ips)),
        None => Ok(Arc::new(sys.host_interface_ips()?)),
    }
}

/// Binds and serves Tier 1 local HTTP/HTTPS, SOCKS5, SSH agent, and SSH TCP listeners.
#[allow(clippy::too_many_lines)]
pub async fn start_local_listeners(
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    config: LocalListenerConfig,
    resolver: Option<Arc<dyn EgressResolver>>,
    host_ips: Option<BTreeSet<IpAddr>>,
) -> Result<LocalEgressListeners, EgressError> {
    ensure_valid_bind_address(config.bind_address)?;
    let sys = Arc::new(SystemEgressResolver::new());
    let fixed_ips = host_ips.map(Arc::new);
    if fixed_ips.is_none() {
        let _ = sys.host_interface_ips()?;
    }
    let resolver: Arc<dyn EgressResolver> =
        resolver.unwrap_or_else(|| Arc::clone(&sys) as Arc<dyn EgressResolver>);
    let cancel = CancellationToken::new();

    // 1. HTTP/HTTPS proxy listener.
    let http_listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
    let http_proxy_addr = http_listener.local_addr()?;
    let basic_auth = Arc::new(format!(
        "{}:{}",
        config.proxy_username, config.proxy_password
    ));
    {
        let (engine, ctx, resolver, sys, fixed_ips, cancel) = (
            Arc::clone(&engine),
            Arc::clone(&ctx),
            Arc::clone(&resolver),
            Arc::clone(&sys),
            fixed_ips.clone(),
            cancel.clone(),
        );
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = (tokio::select! {
                    () = cancel.cancelled() => break,
                    res = http_listener.accept() => res,
                }) else {
                    break;
                };
                let _ = stream.set_nodelay(true);
                let Ok(ips) = current_host_ips(fixed_ips.as_ref(), &sys) else {
                    continue;
                };
                let (engine, ctx, resolver, auth, conn_cancel) = (
                    Arc::clone(&engine),
                    Arc::clone(&ctx),
                    Arc::clone(&resolver),
                    Arc::clone(&basic_auth),
                    cancel.clone(),
                );
                tokio::spawn(async move {
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        _ = serve_proxy_connection(stream, engine, ctx, resolver, ips, Some(auth)) => {}
                    }
                });
            }
        });
    }

    // 2. Optional SOCKS5 TCP listener.
    let socks5_proxy_addr = if config.socks5_enabled {
        let listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
        let addr = listener.local_addr()?;
        let (engine, ctx, resolver, sys, fixed_ips, cancel) = (
            Arc::clone(&engine),
            Arc::clone(&ctx),
            Arc::clone(&resolver),
            Arc::clone(&sys),
            fixed_ips.clone(),
            cancel.clone(),
        );
        let (user, pass) = (config.proxy_username.clone(), config.proxy_password.clone());
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = (tokio::select! {
                    () = cancel.cancelled() => break,
                    res = listener.accept() => res,
                }) else {
                    break;
                };
                let Ok(ips) = current_host_ips(fixed_ips.as_ref(), &sys) else {
                    continue;
                };
                let (engine, ctx, resolver, conn_cancel) = (
                    Arc::clone(&engine),
                    Arc::clone(&ctx),
                    Arc::clone(&resolver),
                    cancel.clone(),
                );
                let creds = Some((user.clone(), pass.clone()));
                tokio::spawn(async move {
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        _ = serve_socks5_connection(stream, engine, ctx, resolver, ips, creds) => {}
                    }
                });
            }
        });
        Some(addr)
    } else {
        None
    };

    // 3. Optional filtered SSH agent Unix socket listener.
    let ssh_agent_socket_path = if let Some(sock_path) = config.ssh_agent_socket_path {
        let listener = bind_hardened_unix_socket(&sock_path)?;
        let (engine, ctx, path_c, cancel) = (
            Arc::clone(&engine),
            Arc::clone(&ctx),
            sock_path.clone(),
            cancel.clone(),
        );
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = (tokio::select! {
                    () = cancel.cancelled() => break,
                    res = listener.accept() => res,
                }) else {
                    break;
                };
                let (engine, ctx, conn_cancel) =
                    (Arc::clone(&engine), Arc::clone(&ctx), cancel.clone());
                tokio::spawn(async move {
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        _ = serve_ssh_agent_connection(stream, engine, ctx) => {}
                    }
                });
            }
            remove_socket_safely(&path_c);
        });
        Some(sock_path)
    } else {
        None
    };

    // 4. Optional pinned Git SSH TCP tunnels with live policy evaluation.
    let mut ssh_tunnel_addrs = Vec::with_capacity(config.ssh_tcp_targets.len());
    for (host, remote_port) in config.ssh_tcp_targets {
        let listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
        let local_addr = listener.local_addr()?;
        ssh_tunnel_addrs.push((host.clone(), remote_port, local_addr));
        let (engine, ctx, resolver, sys, fixed_ips, cancel) = (
            Arc::clone(&engine),
            Arc::clone(&ctx),
            Arc::clone(&resolver),
            Arc::clone(&sys),
            fixed_ips.clone(),
            cancel.clone(),
        );
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = (tokio::select! {
                    () = cancel.cancelled() => break,
                    res = listener.accept() => res,
                }) else {
                    break;
                };
                let Ok(ips) = current_host_ips(fixed_ips.as_ref(), &sys) else {
                    continue;
                };
                let (engine, ctx, resolver, host, conn_cancel) = (
                    Arc::clone(&engine),
                    Arc::clone(&ctx),
                    Arc::clone(&resolver),
                    host.clone(),
                    cancel.clone(),
                );
                tokio::spawn(async move {
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        () = serve_local_ssh_tcp(client, engine, ctx, resolver, ips, host, remote_port) => {}
                    }
                });
            }
        });
    }

    Ok(LocalEgressListeners {
        http_proxy_addr,
        socks5_proxy_addr,
        ssh_agent_socket_path,
        ssh_tunnel_addrs,
        cancel,
    })
}
