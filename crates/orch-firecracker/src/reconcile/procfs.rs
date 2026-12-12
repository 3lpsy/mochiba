use std::time::Duration;

use orch_runtime::RuntimeError;

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub(crate) state: char,
    pub(crate) start_time_ticks: u64,
}

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
pub(crate) fn read_proc_stat(pid: u32) -> std::io::Result<Option<ProcStat>> {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(contents) => Ok(parse_proc_stat(&contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Capture `/proc/<pid>/stat` start time ticks on Linux for PID-recycling protection.
pub(crate) fn capture_start_time_ticks(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        read_proc_stat(pid)
            .ok()
            .flatten()
            .map(|stat| stat.start_time_ticks)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// Return `true` when `pid` still matches `expected_start` and is not a zombie/dead process.
pub(crate) fn is_verified_process_alive(
    pid: u32,
    expected_start: u64,
) -> Result<bool, RuntimeError> {
    #[cfg(target_os = "linux")]
    {
        let Some(stat) = read_proc_stat(pid)
            .map_err(|error| RuntimeError::io("inspect Firecracker process", error))?
        else {
            return Ok(false);
        };
        Ok(stat.start_time_ticks == expected_start && !matches!(stat.state, 'Z' | 'X'))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, expected_start);
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn send_signal_to_pid(
    pid: u32,
    signal: nix::sys::signal::Signal,
) -> Result<bool, RuntimeError> {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;

    let target = i32::try_from(pid)
        .map(Pid::from_raw)
        .map_err(|_| RuntimeError::Backend("Firecracker PID outside platform range".to_owned()))?;
    match kill(target, signal) {
        Ok(()) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(error) => Err(RuntimeError::io(
            "signal Firecracker process",
            std::io::Error::from(error),
        )),
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn wait_until_exited(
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
        let step = (deadline - now).min(Duration::from_millis(25));
        tokio::time::sleep(step).await;
    }
}

#[cfg(target_os = "linux")]
pub(super) fn reap_if_direct_child(pid: u32) {
    use nix::sys::wait::{WaitPidFlag, waitpid};
    use nix::unistd::Pid;

    if let Ok(raw) = i32::try_from(pid) {
        let _ = waitpid(Pid::from_raw(raw), Some(WaitPidFlag::WNOHANG));
    }
}
