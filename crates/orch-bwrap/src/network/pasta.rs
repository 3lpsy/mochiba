use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::Duration;

use orch_runtime::{NetworkIsolationSpec, PublishedPort, RuntimeError};
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::args::{PublishedPortForward, build_pasta_args};
use crate::runner::BwrapCommandRunner;

const MAX_INFO_FD_BYTES: u64 = 4_096;
const MAX_PASTA_STDERR_BYTES: u64 = 4_096;

#[derive(Debug, Deserialize)]
struct BwrapInfo {
    #[serde(rename = "child-pid")]
    child_pid: u32,
}

/// Handle to a running `pasta --splice-only` helper attached to a bubblewrap netns.
pub(crate) struct PastaHandle {
    child: Mutex<Option<Child>>,
    pid: u32,
    start_time_ticks: Option<u64>,
}

impl PastaHandle {
    pub(crate) fn new(child: Option<Child>, pid: u32, start_time_ticks: Option<u64>) -> Self {
        Self {
            child: Mutex::new(child),
            pid,
            start_time_ticks,
        }
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn start_time_ticks(&self) -> Option<u64> {
        self.start_time_ticks
    }

    /// Wait until `pasta` writes a valid PID into `pid_file` (confirming namespace attachment),
    /// or fail immediately with captured bounded stderr if `pasta` exits prematurely.
    pub(crate) async fn wait_until_ready(
        &self,
        pid_file: &Path,
        timeout: Duration,
    ) -> Result<(), RuntimeError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(err) = self.check_premature_exit().await? {
                return Err(err);
            }
            if is_pid_file_ready(pid_file) {
                return Ok(());
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RuntimeError::Timeout(
                    "wait for pasta network helper readiness",
                ));
            }
            tokio::time::sleep((deadline - now).min(Duration::from_millis(10))).await;
        }
    }

    async fn check_premature_exit(&self) -> Result<Option<RuntimeError>, RuntimeError> {
        let mut guard = self.child.lock().await;
        let Some(child) = guard.as_mut() else {
            return Ok(Some(RuntimeError::Backend(
                "pasta helper handle closed before readiness".to_owned(),
            )));
        };
        let Some(status) = child
            .try_wait()
            .map_err(|e| RuntimeError::io("inspect pasta helper", e))?
        else {
            return Ok(None);
        };
        let stderr_note = read_bounded_stderr(child).await;
        let detail = if stderr_note.is_empty() {
            format!("pasta helper exited prematurely with status {status}")
        } else {
            format!("pasta helper exited with status {status}: {stderr_note}")
        };
        Ok(Some(RuntimeError::Backend(detail)))
    }

    pub(crate) async fn terminate(&self) {
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        }
    }
}

impl Drop for PastaHandle {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.try_lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.start_kill();
        }
    }
}

fn is_pid_file_ready(pid_file: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(pid_file) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    std::fs::read_to_string(pid_file)
        .is_ok_and(|text| text.trim().parse::<u32>().is_ok_and(|p| p > 1))
}

async fn read_bounded_stderr(child: &mut Child) -> String {
    let Some(stderr) = child.stderr.take() else {
        return String::new();
    };
    let mut buf = Vec::new();
    let mut reader = stderr.take(MAX_PASTA_STDERR_BYTES);
    let _ = tokio::time::timeout(Duration::from_millis(200), reader.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).trim().to_owned()
}

/// Read `{"child-pid": <pid>}` written by `bwrap --info-fd <fd>` with a strict timeout.
pub(crate) async fn read_bwrap_child_pid(
    info_read_fd: OwnedFd,
    timeout: Duration,
) -> Result<u32, RuntimeError> {
    let reader = tokio::task::spawn_blocking(move || {
        let file = std::fs::File::from(info_read_fd);
        let mut buf = Vec::new();
        file.take(MAX_INFO_FD_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| RuntimeError::io("read bwrap --info-fd", e))?;
        if buf.is_empty() {
            return Err(RuntimeError::Backend(
                "bwrap closed --info-fd before reporting child-pid".to_owned(),
            ));
        }
        if buf.len() as u64 > MAX_INFO_FD_BYTES {
            return Err(RuntimeError::OutputTooLarge);
        }
        let info: BwrapInfo = serde_json::from_slice(&buf).map_err(|_| {
            RuntimeError::Backend("invalid JSON payload on bwrap --info-fd".to_owned())
        })?;
        if info.child_pid <= 1 {
            return Err(RuntimeError::Backend(
                "bwrap reported an invalid child-pid".to_owned(),
            ));
        }
        Ok(info.child_pid)
    });

    tokio::time::timeout(timeout, reader)
        .await
        .map_err(|_| RuntimeError::Timeout("wait for bwrap --info-fd"))?
        .map_err(|_| RuntimeError::Backend("bwrap --info-fd reader task failed".to_owned()))?
}

/// Release `bwrap --block-fd` once `pasta` has confirmed attachment via `--pid`.
pub(crate) fn unblock_bwrap(block_write_fd: OwnedFd) -> Result<(), RuntimeError> {
    let mut file = std::fs::File::from(block_write_fd);
    file.write_all(b"\n")
        .map_err(|e| RuntimeError::io("unblock bwrap --block-fd", e))
}

/// Allocate ephemeral host loopback ports for `published_ports` before invoking `pasta -t`.
pub(crate) fn allocate_ephemeral_loopback_ports(
    ports: &[PublishedPort],
) -> Result<Vec<PublishedPortForward>, RuntimeError> {
    let mut listeners = Vec::with_capacity(ports.len());
    let mut forwards = Vec::with_capacity(ports.len());
    for port in ports {
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .map_err(|e| RuntimeError::io("allocate ephemeral loopback port for pasta", e))?;
        let host_port = listener
            .local_addr()
            .map_err(|e| RuntimeError::io("inspect allocated loopback port", e))?
            .port();
        forwards.push(PublishedPortForward {
            name: port.name.clone(),
            host_port,
            container_port: port.container_port,
        });
        listeners.push(listener);
    }
    drop(listeners);
    Ok(forwards)
}

/// Complete the `bwrap` `--info-fd` / `--block-fd` handshake, wait for `pasta --pid`, then unblock.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn attach_pasta_helper(
    runner: &dyn BwrapCommandRunner,
    pasta_bin: &Path,
    isolation: &NetworkIsolationSpec,
    forwards: &[PublishedPortForward],
    pid_file: &Path,
    info_read_fd: OwnedFd,
    block_write_fd: OwnedFd,
    timeout: Duration,
) -> Result<PastaHandle, RuntimeError> {
    let child_pid = read_bwrap_child_pid(info_read_fd, timeout).await?;
    let mut egress_addrs = vec![isolation.proxy_address];
    egress_addrs.extend(isolation.extra_allowed_tcp.iter().copied());
    let pasta_args = build_pasta_args(child_pid, &egress_addrs, forwards, pid_file)?;
    let pasta = runner.spawn_pasta(pasta_bin, &pasta_args).await?;
    if let Err(err) = pasta.wait_until_ready(pid_file, timeout).await {
        pasta.terminate().await;
        return Err(err);
    }
    if let Err(err) = unblock_bwrap(block_write_fd) {
        pasta.terminate().await;
        return Err(err);
    }
    Ok(pasta)
}
