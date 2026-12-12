use std::collections::BTreeMap;
use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use orch_runtime::{
    EnvironmentValue, LaunchSpec, NetworkPolicy, ProcessEndpoint, RuntimeError, RuntimeProcessId,
};

use crate::args::PublishedPortForward;
use crate::network::{UdsEgressBridge, allocate_ephemeral_loopback_ports};
use crate::platform::{create_memfd, create_pipe_cloexec, kill_process_group_if_present};
use crate::process::remove_sandbox_dir_if_present;

pub(super) struct PastaPipes {
    pub info_read_fd: OwnedFd,
    pub block_write_fd: OwnedFd,
    pub info_raw: RawFd,
    pub block_raw: RawFd,
    pub forwards: Vec<PublishedPortForward>,
}

pub(super) fn setup_pasta_pipes(
    published_ports: &[orch_runtime::PublishedPort],
    keep_fds: &mut Vec<OwnedFd>,
) -> Result<PastaPipes, RuntimeError> {
    let (info_read_fd, info_write_fd) = create_pipe_cloexec()?;
    let (block_read_fd, block_write_fd) = create_pipe_cloexec()?;
    let info_raw = info_write_fd.as_raw_fd();
    let block_raw = block_read_fd.as_raw_fd();
    keep_fds.push(info_write_fd);
    keep_fds.push(block_read_fd);
    let forwards = allocate_ephemeral_loopback_ports(published_ports)?;
    Ok(PastaPipes {
        info_read_fd,
        block_write_fd,
        info_raw,
        block_raw,
        forwards,
    })
}

/// RAII rollback guard ensuring partial spawns or cancelled futures never leak state dirs, ports, or PGIDs.
pub(super) struct SpawnRollbackGuard {
    sandbox_state_dir: PathBuf,
    outbound_ports: Arc<StdMutex<BTreeMap<u16, RuntimeProcessId>>>,
    reserved_ports: Vec<u16>,
    spawned_pgid: Option<u32>,
    is_committed: bool,
}

impl SpawnRollbackGuard {
    pub(super) fn new(
        sandbox_state_dir: PathBuf,
        outbound_ports: Arc<StdMutex<BTreeMap<u16, RuntimeProcessId>>>,
    ) -> Self {
        Self {
            sandbox_state_dir,
            outbound_ports,
            reserved_ports: Vec::new(),
            spawned_pgid: None,
            is_committed: false,
        }
    }

    pub(super) fn record_ports(&mut self, ports: Vec<u16>) {
        self.reserved_ports = ports;
    }

    pub(super) fn record_pgid(&mut self, pgid: u32) {
        self.spawned_pgid = Some(pgid);
    }

    pub(super) fn clear_pgid(&mut self) {
        self.spawned_pgid = None;
    }

    pub(super) fn commit(&mut self) {
        self.is_committed = true;
    }
}

impl Drop for SpawnRollbackGuard {
    fn drop(&mut self) {
        if self.is_committed {
            return;
        }
        if let Some(pgid) = self.spawned_pgid {
            let _ = kill_process_group_if_present(pgid);
        }
        if !self.reserved_ports.is_empty()
            && let Ok(mut table) = self.outbound_ports.lock()
        {
            for port in &self.reserved_ports {
                table.remove(port);
            }
        }
        remove_sandbox_dir_if_present(&self.sandbox_state_dir);
    }
}

pub(super) fn generate_random_hex() -> Result<String, RuntimeError> {
    let mut raw = [0_u8; 8];
    getrandom::fill(&mut raw)
        .map_err(|_| RuntimeError::Backend("CSPRNG unavailable for sandbox ID".into()))?;
    Ok(hex::encode(raw))
}

pub(super) fn generate_sandbox_id() -> Result<String, RuntimeError> {
    Ok(format!("gatehouse-bwrap-{}", generate_random_hex()?))
}

pub(super) fn create_private_dir(path: &Path) -> Result<(), RuntimeError> {
    std::fs::create_dir_all(path)
        .map_err(|e| RuntimeError::io("create bubblewrap state directory", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| RuntimeError::io("chmod bubblewrap state directory", e))?;
    }
    Ok(())
}

/// Retain proxy, CA, Git SSH, and AWS checksum env vars for sandbox PTY shells.
pub(super) fn extract_egress_env(
    env: &orch_runtime::EnvironmentVariables,
) -> Vec<(String, EnvironmentValue)> {
    const FORWARDED_EXACT: &[&str] = &[
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "http_proxy",
        "https_proxy",
        "NO_PROXY",
        "no_proxy",
        "ALL_PROXY",
        "SOCKS_PROXY",
        "all_proxy",
        "socks_proxy",
        "GIT_HTTP_PROXY_AUTHMETHOD",
        "GIT_SSH_COMMAND",
        "SSH_AUTH_SOCK",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
        "REQUESTS_CA_BUNDLE",
        "GIT_SSL_CAINFO",
        "CURL_CA_BUNDLE",
        "CARGO_HTTP_CAINFO",
        "AWS_REQUEST_CHECKSUM_CALCULATION",
    ];
    env.iter()
        .filter(|(name, _)| FORWARDED_EXACT.contains(name))
        .map(|(name, value)| (name.to_owned(), value.clone()))
        .collect()
}

pub(super) fn prepare_memfd(
    name: &CStr,
    payload: Vec<u8>,
    keep_fds: &mut Vec<OwnedFd>,
) -> Result<Option<RawFd>, RuntimeError> {
    if payload.is_empty() {
        return Ok(None);
    }
    let fd = create_memfd(name, payload)?;
    let raw = fd.as_raw_fd();
    keep_fds.push(fd);
    Ok(Some(raw))
}

pub(super) fn collect_endpoints(
    spec: &LaunchSpec,
    uds_bridge: Option<&UdsEgressBridge>,
    use_pasta: bool,
    pasta_forwards: &[PublishedPortForward],
) -> Vec<ProcessEndpoint> {
    if let Some(bridge) = uds_bridge {
        bridge.endpoints().to_vec()
    } else if use_pasta {
        pasta_forwards
            .iter()
            .map(|fwd| ProcessEndpoint {
                name: fwd.name.clone(),
                address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), fwd.host_port),
            })
            .collect()
    } else if spec.network == NetworkPolicy::Outbound {
        spec.published_ports
            .iter()
            .map(|port| ProcessEndpoint {
                name: port.name.clone(),
                address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port.container_port),
            })
            .collect()
    } else {
        Vec::new()
    }
}
