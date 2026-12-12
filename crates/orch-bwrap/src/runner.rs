use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::{PtySession, ResourceLimits, RuntimeError};
use orch_terminal::{HostPtyProcess, PtyHardeningOptions};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use crate::network::PastaHandle;
use crate::platform;
use crate::reconcile::capture_start_time_ticks;

const MAX_PROBE_OUTPUT_BYTES: u64 = 16_384;

/// Output of a bounded runtime probe command (`bwrap --version`, `pasta --version`, etc.).
#[derive(Debug, Clone)]
pub(crate) struct ProbeOutput {
    pub is_success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Request to spawn a `bwrap` process with explicit keep-FD ownership and hardening limits.
pub(crate) struct SpawnBwrapRequest {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub keep_fds: Vec<OwnedFd>,
    pub limits: ResourceLimits,
}

/// Spawned `bwrap` process handle returned by `BwrapCommandRunner`.
pub(crate) struct SpawnedBwrap {
    pub pid: u32,
    pub pgid: u32,
    pub start_time_ticks: Option<u64>,
    pub child: Child,
}

/// Request to spawn a hardened interactive PTY running `bwrap`.
pub(crate) struct SpawnBwrapPtyRequest {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub keep_fds: Vec<OwnedFd>,
    pub limits: ResourceLimits,
    pub columns: u16,
    pub rows: u16,
}

/// Abstraction over OS process spawning for deterministic offline testing.
#[async_trait]
pub(crate) trait BwrapCommandRunner: Send + Sync {
    async fn probe_command(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<ProbeOutput, RuntimeError>;

    async fn spawn_bwrap(&self, request: SpawnBwrapRequest) -> Result<SpawnedBwrap, RuntimeError>;

    async fn spawn_pasta(
        &self,
        program: &Path,
        args: &[String],
    ) -> Result<PastaHandle, RuntimeError>;

    async fn spawn_pty(
        &self,
        request: SpawnBwrapPtyRequest,
    ) -> Result<Arc<dyn PtySession>, RuntimeError>;
}

/// Production runner executing real `bwrap`, `pasta`, and `HostPtyProcess::spawn_hardened`.
#[derive(Debug, Default)]
pub(crate) struct RealCommandRunner;

#[async_trait]
impl BwrapCommandRunner for RealCommandRunner {
    async fn probe_command(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<ProbeOutput, RuntimeError> {
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .env(
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| RuntimeError::io("spawn bubblewrap probe", e))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RuntimeError::Backend("probe stdout unavailable".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| RuntimeError::Backend("probe stderr unavailable".into()))?;

        let work = async {
            let mut out_buf = Vec::new();
            let mut err_buf = Vec::new();
            let mut out_reader = stdout.take(MAX_PROBE_OUTPUT_BYTES);
            let mut err_reader = stderr.take(MAX_PROBE_OUTPUT_BYTES);
            let (out_res, err_res) = tokio::join!(
                out_reader.read_to_end(&mut out_buf),
                err_reader.read_to_end(&mut err_buf),
            );
            out_res.map_err(|e| RuntimeError::io("read probe stdout", e))?;
            err_res.map_err(|e| RuntimeError::io("read probe stderr", e))?;
            let status = child
                .wait()
                .await
                .map_err(|e| RuntimeError::io("wait for bubblewrap probe", e))?;
            Ok(ProbeOutput {
                is_success: status.success(),
                stdout: String::from_utf8_lossy(&out_buf).into_owned(),
                stderr: String::from_utf8_lossy(&err_buf).into_owned(),
            })
        };

        tokio::time::timeout(timeout, work)
            .await
            .map_err(|_| RuntimeError::Timeout("bubblewrap capability probe"))?
    }

    async fn spawn_bwrap(&self, request: SpawnBwrapRequest) -> Result<SpawnedBwrap, RuntimeError> {
        let keep_raw: Vec<_> = request.keep_fds.iter().map(AsRawFd::as_raw_fd).collect();
        let mut command = Command::new(&request.program);
        command
            .args(&request.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        platform::configure_command(&mut command, keep_raw, &request.limits)?;
        let child = command
            .spawn()
            .map_err(|e| RuntimeError::io("spawn bubblewrap process", e))?;
        // Parent drops keep_fds right after spawn so pipe EOFs propagate cleanly.
        drop(request.keep_fds);
        let pid = child
            .id()
            .ok_or_else(|| RuntimeError::Backend("bubblewrap child has no PID".into()))?;
        let start_time_ticks = capture_start_time_ticks(pid);
        Ok(SpawnedBwrap {
            pid,
            pgid: pid,
            start_time_ticks,
            child,
        })
    }

    async fn spawn_pasta(
        &self,
        program: &Path,
        args: &[String],
    ) -> Result<PastaHandle, RuntimeError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .env(
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = command
            .spawn()
            .map_err(|e| RuntimeError::io("spawn pasta network helper", e))?;
        let pid = child
            .id()
            .ok_or_else(|| RuntimeError::Backend("pasta helper has no PID".into()))?;
        let start_time_ticks = capture_start_time_ticks(pid);
        Ok(PastaHandle::new(Some(child), pid, start_time_ticks))
    }

    async fn spawn_pty(
        &self,
        request: SpawnBwrapPtyRequest,
    ) -> Result<Arc<dyn PtySession>, RuntimeError> {
        let keep_raw: Vec<_> = request.keep_fds.iter().map(AsRawFd::as_raw_fd).collect();
        let options = PtyHardeningOptions {
            keep_fds: keep_raw,
            memory_bytes: request.limits.memory_bytes,
            pids: request.limits.pids,
            no_new_privs: true,
        };
        let pty = HostPtyProcess::spawn_hardened(
            &request.program,
            &request.args,
            &[],
            None,
            request.columns,
            request.rows,
            options,
        )
        .map_err(|e| RuntimeError::io("spawn bubblewrap PTY", e))?;
        drop(request.keep_fds);
        Ok(Arc::new(pty))
    }
}
