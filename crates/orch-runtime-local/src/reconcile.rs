use std::time::Duration;

use orch_runtime::{PersistedRuntimeIdentity, RuntimeError, RuntimeReconcileOutcome};

pub(crate) const DEFAULT_RECONCILIATION_GRACE: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub(crate) state: char,
    pub(crate) pgrp: u32,
    pub(crate) start_time_ticks: u64,
}

#[cfg(target_os = "linux")]
pub(crate) fn parse_proc_stat(contents: &str) -> Option<ProcStat> {
    let close = contents.rfind(')')?;
    let mut fields = contents[close + 1..].split_ascii_whitespace();
    let state = fields.next()?.chars().next()?;
    let _ppid = fields.next()?;
    let pgrp = fields.next()?.parse::<u32>().ok()?;
    let start_time_ticks = fields.nth(16)?.parse::<u64>().ok()?;
    Some(ProcStat {
        state,
        pgrp,
        start_time_ticks,
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn read_proc_stat(pid: u32) -> std::io::Result<Option<ProcStat>> {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(contents) => Ok(parse_proc_stat(&contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn capture_local_identity(pid: u32) -> PersistedRuntimeIdentity {
    #[cfg(target_os = "linux")]
    {
        match read_proc_stat(pid) {
            Ok(Some(stat)) => PersistedRuntimeIdentity::Local {
                pid,
                pgid: if stat.pgrp > 1 { stat.pgrp } else { pid },
                start_time_ticks: Some(stat.start_time_ticks),
            },
            _ => PersistedRuntimeIdentity::Local {
                pid,
                pgid: pid,
                start_time_ticks: None,
            },
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        PersistedRuntimeIdentity::Local {
            pid,
            pgid: pid,
            start_time_ticks: None,
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) async fn reconcile_local_process(
    pid: u32,
    process_group: u32,
    start_time_ticks: Option<u64>,
    grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    use nix::sys::signal::Signal;

    let Some(expected_start) = start_time_ticks else {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    };
    let current_pid = std::process::id();
    let current_group = u32::try_from(nix::unistd::getpgrp().as_raw()).unwrap_or(0);
    if pid <= 1 || process_group <= 1 || pid == current_pid || process_group == current_group {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }
    let Some(stat) = read_proc_stat(pid)
        .map_err(|error| RuntimeError::io("inspect persisted local process", error))?
    else {
        return Ok(RuntimeReconcileOutcome::AlreadyExited);
    };
    if stat.start_time_ticks != expected_start {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }
    let use_group = stat.pgrp == process_group;
    if matches!(stat.state, 'Z' | 'X') {
        reap_if_direct_child(pid);
        if !use_group || !has_live_group_member(process_group, pid) {
            return Ok(RuntimeReconcileOutcome::AlreadyExited);
        }
    }
    if !send_signal(pid, process_group, use_group, Signal::SIGTERM)? {
        return Ok(RuntimeReconcileOutcome::AlreadyExited);
    }
    if wait_until_exited(pid, expected_start, process_group, use_group, grace).await? {
        return Ok(RuntimeReconcileOutcome::Terminated);
    }
    if is_verified_alive(pid, expected_start, process_group, use_group)? {
        let _ = send_signal(pid, process_group, use_group, Signal::SIGKILL)?;
        let kill_wait = grace.max(Duration::from_secs(1));
        if !wait_until_exited(pid, expected_start, process_group, use_group, kill_wait).await? {
            return Err(RuntimeError::Timeout(
                "wait for local process reconciliation",
            ));
        }
    }
    Ok(RuntimeReconcileOutcome::Terminated)
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn reconcile_local_process(
    _pid: u32,
    _process_group: u32,
    _start_time_ticks: Option<u64>,
    _grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    Ok(RuntimeReconcileOutcome::SkippedUnverified)
}

#[cfg(target_os = "linux")]
fn send_signal(
    pid: u32,
    process_group: u32,
    use_group: bool,
    signal: nix::sys::signal::Signal,
) -> Result<bool, RuntimeError> {
    use nix::errno::Errno;
    use nix::sys::signal::{kill, killpg};
    use nix::unistd::Pid;

    let raw = if use_group { process_group } else { pid };
    let target = i32::try_from(raw)
        .map(Pid::from_raw)
        .map_err(|_| RuntimeError::Backend("process ID is outside the platform range".into()))?;
    let result = if use_group {
        killpg(target, signal)
    } else {
        kill(target, signal)
    };
    match result {
        Ok(()) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(error) => Err(RuntimeError::io(
            "signal persisted local process",
            std::io::Error::from(error),
        )),
    }
}

#[cfg(target_os = "linux")]
async fn wait_until_exited(
    pid: u32,
    expected_start: u64,
    process_group: u32,
    use_group: bool,
    limit: Duration,
) -> Result<bool, RuntimeError> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        reap_if_direct_child(pid);
        if !is_verified_alive(pid, expected_start, process_group, use_group)? {
            reap_if_direct_child(pid);
            return Ok(true);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(false);
        }
        let step = (deadline - now).min(Duration::from_millis(25));
        tokio::time::sleep(step).await;
    }
}

#[cfg(target_os = "linux")]
fn is_verified_alive(
    pid: u32,
    expected_start: u64,
    process_group: u32,
    use_group: bool,
) -> Result<bool, RuntimeError> {
    if let Some(stat) = read_proc_stat(pid)
        .map_err(|error| RuntimeError::io("inspect persisted local process", error))?
        && stat.start_time_ticks == expected_start
        && !matches!(stat.state, 'Z' | 'X')
    {
        return Ok(true);
    }
    Ok(use_group && has_live_group_member(process_group, pid))
}

#[cfg(target_os = "linux")]
fn reap_if_direct_child(pid: u32) {
    use nix::sys::wait::{WaitPidFlag, waitpid};
    use nix::unistd::Pid;

    if let Ok(raw) = i32::try_from(pid) {
        let _ = waitpid(Pid::from_raw(raw), Some(WaitPidFlag::WNOHANG));
    }
}

#[cfg(target_os = "linux")]
fn has_live_group_member(process_group: u32, leader_pid: u32) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(member_pid) = name.parse::<u32>() else {
            continue;
        };
        if member_pid == leader_pid {
            continue;
        }
        if let Ok(Some(stat)) = read_proc_stat(member_pid)
            && stat.pgrp == process_group
            && !matches!(stat.state, 'Z' | 'X')
        {
            return true;
        }
    }
    false
}
