use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::str::FromStr;

use orch_runtime::RuntimeError;
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::process::Command;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Configuration for the in-sandbox `bwrap-net-bridge` process wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetBridgeConfig {
    /// Outbound mappings: `<loopback_ip:port>=<unix_socket_path>`.
    pub outbound: Vec<String>,
    /// Optional reverse inbound mappings: `<unix_socket_path>=<127.0.0.1:container_port>`.
    pub inbound: Vec<String>,
    /// Target command argv (`[executable, args...]`) to execute inside the sandbox.
    pub command: Vec<String>,
}

/// Bind in-sandbox loopback TCP -> UDS outbound proxies and UDS -> loopback TCP inbound proxies,
/// run the wrapped command with inherited stdio/TTY, and return its exact exit code (or `128 + sig`).
pub async fn run_bwrap_net_bridge(config: NetBridgeConfig) -> Result<i32, RuntimeError> {
    let (program, args) = config
        .command
        .split_first()
        .ok_or_else(|| RuntimeError::invalid("net_bridge.command", "must not be empty"))?;
    if program.trim().is_empty() || program.contains('\0') {
        return Err(RuntimeError::invalid(
            "net_bridge.command",
            "executable must not be empty",
        ));
    }

    let outbound_specs = parse_outbound_mappings(&config.outbound)?;
    let inbound_specs = parse_inbound_mappings(&config.inbound)?;

    let cancel = CancellationToken::new();
    let mut tasks: Vec<JoinHandle<()>> =
        Vec::with_capacity(outbound_specs.len() + inbound_specs.len());
    let mut created_inbound_sockets = Vec::with_capacity(inbound_specs.len());

    for (listen_addr, sock_path) in outbound_specs {
        let listener = TcpListener::bind(listen_addr)
            .await
            .map_err(|e| RuntimeError::io("bind sandbox loopback proxy listener", e))?;
        let token = cancel.clone();
        tasks.push(tokio::spawn(async move {
            run_outbound_tcp_loop(listener, sock_path, token).await;
        }));
    }

    for (sock_path, target_addr) in inbound_specs {
        if sock_path.exists() {
            let _ = std::fs::remove_file(&sock_path);
        }
        let listener = UnixListener::bind(&sock_path)
            .map_err(|e| RuntimeError::io("bind sandbox inbound UDS listener", e))?;
        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| RuntimeError::io("chmod sandbox inbound UDS listener", e))?;
        created_inbound_sockets.push(sock_path);
        let token = cancel.clone();
        tasks.push(tokio::spawn(async move {
            run_inbound_uds_loop(listener, target_addr, token).await;
        }));
    }

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| RuntimeError::io("spawn sandboxed command", e))?;

    let status = wait_and_forward_signals(&mut child).await?;
    cancel.cancel();
    for task in tasks {
        task.abort();
    }
    for path in created_inbound_sockets {
        let _ = std::fs::remove_file(path);
    }

    let exit_code = status
        .code()
        .or_else(|| status.signal().map(|sig| 128 + sig))
        .unwrap_or(1);
    Ok(exit_code)
}

fn parse_outbound_mappings(raw: &[String]) -> Result<Vec<(SocketAddr, PathBuf)>, RuntimeError> {
    let mut parsed = Vec::with_capacity(raw.len());
    for entry in raw {
        let (addr_str, path_str) = entry.split_once('=').ok_or_else(|| {
            RuntimeError::invalid("net_bridge.outbound", "expected <ip:port>=<socket_path>")
        })?;
        let addr = SocketAddr::from_str(addr_str).map_err(|_| {
            RuntimeError::invalid("net_bridge.outbound", "invalid loopback socket address")
        })?;
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(RuntimeError::invalid(
                "net_bridge.outbound",
                "requires a non-zero loopback address",
            ));
        }
        let path = ensure_clean_socket_path(path_str, "net_bridge.outbound")?;
        parsed.push((addr, path));
    }
    Ok(parsed)
}

fn parse_inbound_mappings(raw: &[String]) -> Result<Vec<(PathBuf, SocketAddr)>, RuntimeError> {
    let mut parsed = Vec::with_capacity(raw.len());
    for entry in raw {
        let (path_str, addr_str) = entry.split_once('=').ok_or_else(|| {
            RuntimeError::invalid("net_bridge.inbound", "expected <socket_path>=<ip:port>")
        })?;
        let path = ensure_clean_socket_path(path_str, "net_bridge.inbound")?;
        let addr = SocketAddr::from_str(addr_str).map_err(|_| {
            RuntimeError::invalid("net_bridge.inbound", "invalid loopback target address")
        })?;
        if !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(RuntimeError::invalid(
                "net_bridge.inbound",
                "requires a non-zero loopback target address",
            ));
        }
        parsed.push((path, addr));
    }
    Ok(parsed)
}

fn ensure_clean_socket_path(raw: &str, field: &'static str) -> Result<PathBuf, RuntimeError> {
    let path = Path::new(raw);
    if raw.is_empty()
        || raw.len() > 104
        || raw.contains('\0')
        || !path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(RuntimeError::invalid(
            field,
            "requires a clean absolute socket path",
        ));
    }
    Ok(path.to_path_buf())
}

async fn run_outbound_tcp_loop(
    listener: TcpListener,
    sock_path: PathBuf,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((mut tcp, _)) = accepted else {
                    break;
                };
                let _ = tcp.set_nodelay(true);
                let path = sock_path.clone();
                let conn_cancel = cancel.clone();
                tokio::spawn(async move {
                    let Ok(mut uds) = UnixStream::connect(&path).await else {
                        return;
                    };
                    tokio::select! {
                        () = conn_cancel.cancelled() => {}
                        _ = tokio::io::copy_bidirectional(&mut tcp, &mut uds) => {}
                    }
                });
            }
        }
    }
}

async fn run_inbound_uds_loop(
    listener: UnixListener,
    target_addr: SocketAddr,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((mut uds, _)) = accepted else {
                    break;
                };
                let conn_cancel = cancel.clone();
                tokio::spawn(async move {
                    let Ok(mut tcp) = TcpStream::connect(target_addr).await else {
                        return;
                    };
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

async fn wait_and_forward_signals(
    child: &mut tokio::process::Child,
) -> Result<std::process::ExitStatus, RuntimeError> {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    use tokio::signal::unix::{SignalKind, signal};

    let mut sigterm = signal(SignalKind::terminate())
        .map_err(|e| RuntimeError::io("register SIGTERM handler", e))?;
    let mut sigint = signal(SignalKind::interrupt())
        .map_err(|e| RuntimeError::io("register SIGINT handler", e))?;

    loop {
        tokio::select! {
            status = child.wait() => {
                return status.map_err(|e| RuntimeError::io("wait for sandboxed command", e));
            }
            _ = sigterm.recv() => {
                if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
                    let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
                }
            }
            _ = sigint.recv() => {
                if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
                    let _ = kill(Pid::from_raw(pid), Signal::SIGINT);
                }
            }
        }
    }
}
