use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;

use nix::errno::Errno;
use nix::sys::prctl::set_no_new_privs;
use nix::sys::resource::{Resource, getrlimit, rlim_t, setrlimit};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::{Pid, getpgrp, setpgid};
use orch_runtime::{HostIdentity, ProcessSignal, ResourceLimits, RuntimeError};
use tokio::process::Command;

const FALLBACK_MAX_FD_LIMIT: i32 = 1_048_576;
const FALLBACK_MIN_FD_LIMIT: i32 = 1_024;

/// Configure async-signal-safe FD hygiene, process group, optional rlimits, and `PR_SET_NO_NEW_PRIVS`.
#[allow(unsafe_code)]
pub(crate) fn configure_command(
    command: &mut Command,
    keep_fds: Vec<RawFd>,
    limits: &ResourceLimits,
) -> Result<(), RuntimeError> {
    let memory_bytes = limits
        .memory_bytes
        .map(rlim_t::try_from)
        .transpose()
        .map_err(|_| RuntimeError::invalid("resource_limits.memory_bytes", "is too large"))?;
    let pids = limits.pids.map(rlim_t::from);
    let max_fd = max_open_fd();

    unsafe {
        command.as_std_mut().pre_exec(move || {
            const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
            let result = libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, CLOSE_RANGE_CLOEXEC);
            let cloexec_done = if result == 0 {
                true
            } else {
                let error = io::Error::last_os_error();
                if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL)) {
                    false
                } else {
                    return Err(error);
                }
            };
            if !cloexec_done {
                for fd in 3..max_fd {
                    if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                        let error = io::Error::last_os_error();
                        if error.raw_os_error() != Some(libc::EBADF) {
                            return Err(error);
                        }
                    }
                }
            }
            // Clear FD_CLOEXEC strictly for the explicitly allowlisted descriptors.
            for &fd in &keep_fds {
                if fd >= 3 {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
            }
            setpgid(Pid::from_raw(0), Pid::from_raw(0)).map_err(io::Error::from)?;
            if let Some(value) = memory_bytes {
                setrlimit(Resource::RLIMIT_AS, value, value).map_err(io::Error::from)?;
            }
            if let Some(value) = pids {
                setrlimit(Resource::RLIMIT_NPROC, value, value).map_err(io::Error::from)?;
            }
            set_no_new_privs().map_err(io::Error::from)?;
            Ok(())
        });
    }
    Ok(())
}

fn max_open_fd() -> i32 {
    getrlimit(Resource::RLIMIT_NOFILE)
        .ok()
        .and_then(|(soft, _)| i32::try_from(soft).ok())
        .map_or(FALLBACK_MAX_FD_LIMIT, |limit| {
            limit.clamp(FALLBACK_MIN_FD_LIMIT, FALLBACK_MAX_FD_LIMIT)
        })
}

#[allow(clippy::unnecessary_wraps)]
pub(crate) fn current_host_identity() -> Option<HostIdentity> {
    Some(HostIdentity::current())
}

pub(crate) fn signal_process_group(
    process_group_id: u32,
    signal: ProcessSignal,
) -> Result<(), RuntimeError> {
    let current_pid = std::process::id();
    let current_group = u32::try_from(getpgrp().as_raw()).unwrap_or(0);
    if process_group_id <= 1 || process_group_id == current_pid || process_group_id == current_group
    {
        return Err(RuntimeError::Backend(
            "refusing to signal protected process group".to_owned(),
        ));
    }
    let signal = match signal {
        ProcessSignal::Interrupt => Signal::SIGINT,
        ProcessSignal::Terminate => Signal::SIGTERM,
        ProcessSignal::Kill => Signal::SIGKILL,
        ProcessSignal::Suspend => Signal::SIGSTOP,
        ProcessSignal::Resume => Signal::SIGCONT,
    };
    let target = i32::try_from(process_group_id)
        .map(Pid::from_raw)
        .map_err(|_| {
            RuntimeError::Backend("process group ID is outside the platform range".to_owned())
        })?;
    killpg(target, signal).map_err(|error| {
        RuntimeError::io("signal bubblewrap process group", io::Error::from(error))
    })
}

pub(crate) fn kill_process_group_if_present(pgid: u32) -> Result<(), RuntimeError> {
    let current_pid = std::process::id();
    let current_group = u32::try_from(getpgrp().as_raw()).unwrap_or(0);
    if pgid <= 1 || pgid == current_pid || pgid == current_group {
        return Ok(());
    }
    let target = i32::try_from(pgid).map(Pid::from_raw).map_err(|_| {
        RuntimeError::Backend("process group ID is outside the platform range".to_owned())
    })?;
    match killpg(target, Signal::SIGKILL) {
        Ok(()) | Err(Errno::ESRCH) => Ok(()),
        Err(error) => Err(RuntimeError::io(
            "clean up bubblewrap process group",
            io::Error::from(error),
        )),
    }
}
