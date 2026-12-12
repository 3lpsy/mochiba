use orch_runtime::RuntimeError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub(crate) state: char,
    pub(crate) pgrp: u32,
    pub(crate) start_time_ticks: u64,
}

/// Parse `/proc/<pid>/stat` safely even when `comm` contains spaces or parentheses.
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

/// Verify that `pid` is live (non-zombie), has matching `start_time_ticks`, and belongs to `pgrp`.
pub(crate) fn is_verified_process_with_pgrp(
    pid: u32,
    expected_start: u64,
    expected_pgrp: u32,
) -> Result<bool, RuntimeError> {
    #[cfg(target_os = "linux")]
    {
        let Some(stat) = read_proc_stat(pid)
            .map_err(|error| RuntimeError::io("inspect bubblewrap process", error))?
        else {
            return Ok(false);
        };
        Ok(stat.start_time_ticks == expected_start
            && stat.pgrp == expected_pgrp
            && !matches!(stat.state, 'Z' | 'X'))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, expected_start, expected_pgrp);
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn read_proc_stat(pid: u32) -> std::io::Result<Option<ProcStat>> {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(contents) => Ok(parse_proc_stat(&contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn is_verified_process_alive(
    pid: u32,
    expected_start: u64,
) -> Result<bool, RuntimeError> {
    let Some(stat) = read_proc_stat(pid)
        .map_err(|error| RuntimeError::io("inspect bubblewrap process", error))?
    else {
        return Ok(false);
    };
    Ok(stat.start_time_ticks == expected_start && !matches!(stat.state, 'Z' | 'X'))
}

#[cfg(target_os = "linux")]
pub(super) fn reap_if_direct_child(pid: u32) {
    use nix::sys::wait::{WaitPidFlag, waitpid};
    use nix::unistd::Pid;

    if let Ok(raw) = i32::try_from(pid) {
        let _ = waitpid(Pid::from_raw(raw), Some(WaitPidFlag::WNOHANG));
    }
}
