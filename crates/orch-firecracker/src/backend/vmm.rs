use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::RuntimeError;
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::time::Instant;

use crate::jail::{SessionLayout, VmmCommand};
use crate::reconcile::capture_start_time_ticks;

/// Spawned Firecracker VMM process paired with its PID and Linux start-time ticks.
pub(crate) struct SpawnedVmm {
    pub child: Child,
    pub pid: u32,
    pub start_time_ticks: Option<u64>,
}

/// Abstracts spawning the Firecracker (or jailer) process and awaiting API socket readiness.
#[async_trait]
pub(crate) trait VmmLauncher: Send + Sync {
    async fn launch(
        &self,
        command: &VmmCommand,
        layout: &SessionLayout,
        ready_timeout: Duration,
    ) -> Result<SpawnedVmm, RuntimeError>;
}

/// Default production launcher that spawns Firecracker/jailer as a detached child process.
#[derive(Debug, Default)]
pub(crate) struct SystemVmmLauncher;

#[async_trait]
impl VmmLauncher for SystemVmmLauncher {
    async fn launch(
        &self,
        command: &VmmCommand,
        layout: &SessionLayout,
        ready_timeout: Duration,
    ) -> Result<SpawnedVmm, RuntimeError> {
        let mut proc_cmd = Command::new(&command.program);
        proc_cmd
            .args(&command.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        let mut child = proc_cmd
            .spawn()
            .map_err(|error| RuntimeError::io("spawn Firecracker VMM", error))?;
        let pid = child.id().ok_or_else(|| {
            RuntimeError::Backend("Firecracker VMM exited immediately".to_owned())
        })?;
        let start_time_ticks = capture_start_time_ticks(pid);

        if let Err(error) =
            wait_for_socket(&mut child, &layout.api_socket_host, ready_timeout).await
        {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
            return Err(error);
        }
        Ok(SpawnedVmm {
            child,
            pid,
            start_time_ticks,
        })
    }
}

/// Wait until the Firecracker API socket is accepting connections, failing fast if the VMM exits.
pub(crate) async fn wait_for_socket(
    child: &mut Child,
    socket: &Path,
    ready_timeout: Duration,
) -> Result<(), RuntimeError> {
    let deadline = Instant::now() + ready_timeout;
    loop {
        if UnixStream::connect(socket).await.is_ok() {
            return Ok(());
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|error| RuntimeError::io("poll Firecracker VMM startup", error))?
        {
            return Err(RuntimeError::Backend(format!(
                "Firecracker VMM exited before API socket was ready (status {status})"
            )));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(RuntimeError::Timeout("wait for Firecracker API socket"));
        }
        tokio::time::sleep((deadline - now).min(Duration::from_millis(20))).await;
    }
}
