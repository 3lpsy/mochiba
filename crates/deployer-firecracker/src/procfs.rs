use std::path::Path;
use std::time::Duration;

use deployer::DeployError;

use crate::api::FirecrackerApiClient;

const CTRL_ALT_DEL_WAIT: Duration = Duration::from_secs(1);
const SIGTERM_WAIT: Duration = Duration::from_secs(1);
const SIGKILL_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub(crate) state: char,
    pub(crate) start_time_ticks: u64,
}

/// Parse process state (field 3) and `start_time_ticks` (field 22) after `rfind(')')`.
pub(crate) fn parse_proc_stat(contents: &str) -> Option<ProcStat> {
    let close = contents.rfind(')')?;
    let mut fields = contents[close + 1..].split_ascii_whitespace();
    let state = fields.next()?.chars().next()?;
    let start_time_ticks = fields.nth(18)?.parse::<u64>().ok()?;
    Some(ProcStat {
        state,
        start_time_ticks,
    })
}

pub(crate) fn read_proc_stat(pid: u32) -> std::io::Result<Option<ProcStat>> {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(contents) => Ok(parse_proc_stat(&contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn capture_start_time_ticks(pid: u32) -> Option<u64> {
    read_proc_stat(pid)
        .ok()
        .flatten()
        .map(|stat| stat.start_time_ticks)
}

/// Return `true` only if `pid` is not init/self, matches `expected_start`, and is not zombie/dead.
pub(crate) fn is_verified_alive(pid: u32, expected_start: u64) -> Result<bool, DeployError> {
    if pid <= 1 || pid == std::process::id() {
        return Ok(false);
    }
    let Some(stat) = read_proc_stat(pid).map_err(|_| DeployError::Unavailable)? else {
        return Ok(false);
    };
    Ok(stat.start_time_ticks == expected_start && !matches!(stat.state, 'Z' | 'X'))
}

/// Escalating verified shutdown: `SendCtrlAltDel` -> re-verify -> `SIGTERM` -> re-verify -> `SIGKILL`.
pub(crate) async fn stop_verified_vmm(
    pid: u32,
    expected_start: u64,
    api_socket: Option<&Path>,
) -> Result<(), DeployError> {
    if !is_verified_alive(pid, expected_start)? {
        reap_if_direct_child(pid);
        return Ok(());
    }

    if let Some(socket) = api_socket
        && socket.exists()
    {
        let _ = FirecrackerApiClient::new(socket)
            .with_timeout(Duration::from_secs(2))
            .send_ctrl_alt_del()
            .await;
        if wait_until_exited(pid, expected_start, CTRL_ALT_DEL_WAIT).await? {
            return Ok(());
        }
    }

    if is_verified_alive(pid, expected_start)? {
        send_signal(pid, nix::sys::signal::Signal::SIGTERM)?;
        if wait_until_exited(pid, expected_start, SIGTERM_WAIT).await? {
            return Ok(());
        }
    }

    if is_verified_alive(pid, expected_start)? {
        send_signal(pid, nix::sys::signal::Signal::SIGKILL)?;
        if wait_until_exited(pid, expected_start, SIGKILL_WAIT).await? {
            return Ok(());
        }
    }

    if is_verified_alive(pid, expected_start)? {
        Err(DeployError::Unavailable)
    } else {
        Ok(())
    }
}

fn send_signal(pid: u32, signal: nix::sys::signal::Signal) -> Result<(), DeployError> {
    if pid <= 1 || pid == std::process::id() {
        return Ok(());
    }
    let raw = i32::try_from(pid).map_err(|_| DeployError::Unavailable)?;
    match nix::sys::signal::kill(nix::unistd::Pid::from_raw(raw), signal) {
        Ok(()) | Err(nix::errno::Errno::ESRCH) => Ok(()),
        Err(_) => Err(DeployError::Unavailable),
    }
}

async fn wait_until_exited(
    pid: u32,
    expected_start: u64,
    limit: Duration,
) -> Result<bool, DeployError> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        reap_if_direct_child(pid);
        if !is_verified_alive(pid, expected_start)? {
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

fn reap_if_direct_child(pid: u32) {
    if let Ok(raw) = i32::try_from(pid) {
        let _ = nix::sys::wait::waitpid(
            nix::unistd::Pid::from_raw(raw),
            Some(nix::sys::wait::WaitPidFlag::WNOHANG),
        );
    }
}
