use std::path::Path;
use std::time::Duration;

use orch_runtime::{
    PersistedRuntimeIdentity, RuntimeError, RuntimeProcessId, RuntimeReconcileOutcome,
};

use crate::config::ensure_clean_absolute;

#[cfg(target_os = "linux")]
use super::procfs::{is_verified_process_alive, read_proc_stat, reap_if_direct_child};

/// Reconcile a persisted bubblewrap sandbox and any companion `pasta` helper independently.
pub(crate) async fn reconcile_bwrap_sandbox(
    configured_state_dir: &Path,
    process_id: &RuntimeProcessId,
    identity: &PersistedRuntimeIdentity,
    grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    identity.ensure_valid()?;
    let PersistedRuntimeIdentity::Bwrap {
        sandbox_id,
        pid,
        pgid: process_group_id,
        start_time_ticks,
        pasta_pid,
        pasta_start_time_ticks,
        state_dir,
    } = identity
    else {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "expected a bubblewrap runtime identity",
        ));
    };

    let expected_process_id = format!("bwrap:{sandbox_id}");
    if process_id.as_str() != expected_process_id {
        return Err(RuntimeError::invalid(
            "runtime_identity.sandbox_id",
            "does not match the reconciled process_id",
        ));
    }

    let state_path = Path::new(state_dir);
    ensure_clean_absolute(state_path, "runtime_identity.state_dir")?;
    let expected_state_dir = configured_state_dir.join(sandbox_id);
    if state_path != expected_state_dir {
        return Err(RuntimeError::invalid(
            "runtime_identity.state_dir",
            "must exactly match configured bwrap.state_dir/<sandbox_id>",
        ));
    }
    ensure_not_symlink(state_path)?;

    // Reconcile bwrap and pasta independently without short-circuiting so orphaned pasta is reaped.
    let bwrap_outcome =
        reconcile_verified_process(*pid, Some(*process_group_id), *start_time_ticks, grace).await?;
    let pasta_outcome = match pasta_pid {
        Some(p) => reconcile_verified_process(*p, None, *pasta_start_time_ticks, grace).await?,
        None => RuntimeReconcileOutcome::AlreadyExited,
    };

    cleanup_verified_state_dir(state_path)?;
    Ok(combine_outcomes(bwrap_outcome, pasta_outcome))
}

/// Combine independent process reconciliation outcomes: `Terminated > SkippedUnverified > AlreadyExited`.
pub(crate) const fn combine_outcomes(
    first: RuntimeReconcileOutcome,
    second: RuntimeReconcileOutcome,
) -> RuntimeReconcileOutcome {
    use RuntimeReconcileOutcome::{AlreadyExited, SkippedUnverified, Terminated};
    match (first, second) {
        (Terminated, _) | (_, Terminated) => Terminated,
        (SkippedUnverified, _) | (_, SkippedUnverified) => SkippedUnverified,
        (AlreadyExited, AlreadyExited) => AlreadyExited,
    }
}

fn ensure_not_symlink(path: &Path) -> Result<(), RuntimeError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(RuntimeError::invalid(
            "runtime_identity.state_dir",
            "sandbox state directory must not be a symlink",
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RuntimeError::io(
            "inspect bubblewrap state directory",
            error,
        )),
    }
}

fn cleanup_verified_state_dir(path: &Path) -> Result<(), RuntimeError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(RuntimeError::invalid(
            "runtime_identity.state_dir",
            "sandbox state directory must not be a symlink",
        )),
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path)
            .map_err(|e| RuntimeError::io("remove bubblewrap state directory", e)),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RuntimeError::io(
            "inspect bubblewrap state directory",
            error,
        )),
    }
}

#[cfg(target_os = "linux")]
async fn reconcile_verified_process(
    pid: u32,
    process_group_id: Option<u32>,
    start_time_ticks: Option<u64>,
    grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    use nix::sys::signal::Signal;
    use nix::unistd::getpgrp;

    let Some(expected_start) = start_time_ticks else {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    };
    let self_pid = std::process::id();
    let self_group = u32::try_from(getpgrp().as_raw()).unwrap_or(0);
    if pid <= 1 || pid == self_pid || pid == self_group {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }

    let safe_group = process_group_id.filter(|&g| g > 1 && g != self_pid && g != self_group);
    if process_group_id.is_some() && safe_group.is_none() {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }

    let stat = read_proc_stat(pid)
        .map_err(|error| RuntimeError::io("inspect persisted bubblewrap PID", error))?;
    let verified_group = match stat {
        None => return Ok(RuntimeReconcileOutcome::AlreadyExited),
        Some(actual) if actual.start_time_ticks != expected_start => {
            return Ok(RuntimeReconcileOutcome::SkippedUnverified);
        }
        Some(actual) if matches!(actual.state, 'Z' | 'X') => {
            reap_if_direct_child(pid);
            return Ok(RuntimeReconcileOutcome::AlreadyExited);
        }
        // Only signal the process group if /proc/<pid>/stat confirms pgrp matches.
        Some(actual) => safe_group.filter(|&g| actual.pgrp == g),
    };

    let signaled = send_signal_verified(pid, verified_group, Signal::SIGTERM)?;
    if !signaled {
        return Ok(RuntimeReconcileOutcome::AlreadyExited);
    }
    if wait_until_exited(pid, expected_start, grace).await? {
        return Ok(RuntimeReconcileOutcome::Terminated);
    }
    if is_verified_process_alive(pid, expected_start)? {
        let _ = send_signal_verified(pid, verified_group, Signal::SIGKILL)?;
        let kill_wait = grace.max(Duration::from_secs(1));
        if !wait_until_exited(pid, expected_start, kill_wait).await? {
            return Err(RuntimeError::Timeout(
                "wait for bubblewrap process reconciliation",
            ));
        }
    }
    Ok(RuntimeReconcileOutcome::Terminated)
}

#[cfg(target_os = "linux")]
fn send_signal_verified(
    pid: u32,
    process_group_id: Option<u32>,
    signal: nix::sys::signal::Signal,
) -> Result<bool, RuntimeError> {
    use nix::errno::Errno;
    use nix::sys::signal::{kill, killpg};
    use nix::unistd::Pid;

    let mut any_sent = false;
    if let Some(group) = process_group_id {
        let target = i32::try_from(group)
            .map(Pid::from_raw)
            .map_err(|_| RuntimeError::Backend("bubblewrap PGID outside platform range".into()))?;
        match killpg(target, signal) {
            Ok(()) => any_sent = true,
            Err(Errno::ESRCH) => {}
            Err(error) => {
                return Err(RuntimeError::io(
                    "signal bubblewrap process group",
                    std::io::Error::from(error),
                ));
            }
        }
    }
    let target = i32::try_from(pid)
        .map(Pid::from_raw)
        .map_err(|_| RuntimeError::Backend("bubblewrap PID outside platform range".into()))?;
    match kill(target, signal) {
        Ok(()) => any_sent = true,
        Err(Errno::ESRCH) => {}
        Err(error) => {
            return Err(RuntimeError::io(
                "signal bubblewrap process",
                std::io::Error::from(error),
            ));
        }
    }
    Ok(any_sent)
}

#[cfg(target_os = "linux")]
async fn wait_until_exited(
    pid: u32,
    expected_start: u64,
    limit: Duration,
) -> Result<bool, RuntimeError> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        reap_if_direct_child(pid);
        if !is_verified_process_alive(pid, expected_start)? {
            reap_if_direct_child(pid);
            return Ok(true);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(false);
        }
        tokio::time::sleep((deadline - now).min(Duration::from_millis(25))).await;
    }
}

#[cfg(not(target_os = "linux"))]
async fn reconcile_verified_process(
    _pid: u32,
    _pgid: Option<u32>,
    _start_time_ticks: Option<u64>,
    _grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    Ok(RuntimeReconcileOutcome::SkippedUnverified)
}
