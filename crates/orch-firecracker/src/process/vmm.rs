use std::time::Duration;

use orch_runtime::{ProcessExit, ProcessInspection, RuntimeError};
use tokio::process::Child;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

use super::handle::FirecrackerProcess;
use crate::reconcile::is_verified_process_alive;

#[derive(Debug, Clone, Copy)]
pub(super) enum VmmControl {
    Terminate,
    Kill,
}

/// Spawn a dedicated reaper task that owns `Child` so `wait()`, `signal()`, and `stop_vmm()` never deadlock.
pub(super) fn spawn_vmm_reaper(
    mut child: Child,
    pid: u32,
    start_time_ticks: Option<u64>,
) -> (
    mpsc::Sender<VmmControl>,
    watch::Receiver<Option<ProcessExit>>,
) {
    let (control_tx, mut control_rx) = mpsc::channel(8);
    let (exit_tx, exit_rx) = watch::channel(None);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                status = child.wait() => {
                    let exit = match status {
                        Ok(status) => exit_from_status(status),
                        Err(_) => ProcessExit {
                            code: None,
                            signal: None,
                            is_success: false,
                        },
                    };
                    let _ = exit_tx.send(Some(exit));
                    break;
                }
                Some(command) = control_rx.recv() => {
                    if let Ok(Some(status)) = child.try_wait() {
                        let _ = exit_tx.send(Some(exit_from_status(status)));
                        break;
                    }
                    match command {
                        VmmControl::Terminate => {
                            send_verified_sigterm(pid, start_time_ticks);
                        }
                        VmmControl::Kill => {
                            let _ = child.start_kill();
                        }
                    }
                }
            }
        }
    });

    (control_tx, exit_rx)
}

#[cfg(target_os = "linux")]
fn send_verified_sigterm(pid: u32, start_time_ticks: Option<u64>) {
    if let Some(expected_start) = start_time_ticks
        && is_verified_process_alive(pid, expected_start).unwrap_or(false)
    {
        let _ = crate::reconcile::send_signal_to_pid(pid, nix::sys::signal::Signal::SIGTERM);
    }
}

#[cfg(not(target_os = "linux"))]
fn send_verified_sigterm(_pid: u32, _start_time_ticks: Option<u64>) {}

impl FirecrackerProcess {
    pub(crate) async fn inspect_live(&self) -> Result<ProcessInspection, RuntimeError> {
        if let Some(exit) = self.supervisor.cached_exit() {
            return Ok(ProcessInspection::Exited(exit));
        }
        if let Some(exit) = *self.vmm_exit_rx.borrow() {
            return Ok(ProcessInspection::Exited(exit));
        }
        if let Some(expected_start) = self.start_time_ticks
            && !is_verified_process_alive(self.pid, expected_start)?
        {
            return Ok(ProcessInspection::Missing);
        }
        match self
            .api
            .clone()
            .with_timeout(Duration::from_secs(2))
            .instance_info()
            .await
        {
            Ok(info) if info.state.eq_ignore_ascii_case("running") => {
                Ok(ProcessInspection::Running)
            }
            Ok(_) | Err(_) => {
                if let Some(exit) = *self.vmm_exit_rx.borrow() {
                    Ok(ProcessInspection::Exited(exit))
                } else {
                    Ok(ProcessInspection::Missing)
                }
            }
        }
    }

    pub(super) async fn wait_vmm_exit(&self) -> Result<ProcessExit, RuntimeError> {
        let mut rx = self.vmm_exit_rx.clone();
        loop {
            if let Some(exit) = *rx.borrow() {
                return Ok(exit);
            }
            if rx.changed().await.is_err() {
                return Ok((*rx.borrow()).unwrap_or(ProcessExit {
                    code: None,
                    signal: None,
                    is_success: false,
                }));
            }
        }
    }

    /// Gracefully stop the microVM via `SendCtrlAltDel` -> verified `SIGTERM` -> `SIGKILL`.
    pub(crate) async fn stop_vmm(&self) -> Result<(), RuntimeError> {
        self.supervisor.close_writer().await;
        if self.vmm_exit_rx.borrow().is_some() {
            return Ok(());
        }

        let _ = self
            .api
            .clone()
            .with_timeout(Duration::from_secs(2))
            .send_ctrl_alt_del()
            .await;
        let half_grace = (self.shutdown_grace / 2).max(Duration::from_millis(50));
        if self.wait_vmm_exit_bounded(half_grace).await {
            return Ok(());
        }

        let _ = self.vmm_control_tx.send(VmmControl::Terminate).await;
        if self.wait_vmm_exit_bounded(half_grace).await {
            return Ok(());
        }

        let _ = self.vmm_control_tx.send(VmmControl::Kill).await;
        let kill_wait = self.shutdown_grace.max(Duration::from_secs(1));
        if self.wait_vmm_exit_bounded(kill_wait).await {
            Ok(())
        } else {
            Err(RuntimeError::Timeout("wait for Firecracker VMM kill"))
        }
    }

    async fn wait_vmm_exit_bounded(&self, limit: Duration) -> bool {
        timeout(limit, self.wait_vmm_exit()).await.is_ok()
    }
}

fn exit_from_status(status: std::process::ExitStatus) -> ProcessExit {
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let signal = None;
    ProcessExit {
        code: status.code(),
        signal,
        is_success: status.success(),
    }
}
