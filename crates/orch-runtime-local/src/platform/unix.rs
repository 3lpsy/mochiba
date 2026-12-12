use std::io;
use std::os::unix::process::CommandExt;

use nix::errno::Errno;
use nix::sys::prctl::set_no_new_privs;
use nix::sys::resource::{Resource, getrlimit, rlim_t, setrlimit};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::{Gid, Pid, Uid, getpgrp, setgid, setgroups, setpgid, setuid};
use orch_runtime::{HostIdentity, ProcessSignal, ResourceLimits, RuntimeError, RuntimeIdentity};
use tokio::process::Command;

const FALLBACK_MAX_FD_LIMIT: i32 = 1_048_576;
const FALLBACK_MIN_FD_LIMIT: i32 = 1_024;

/// The closure only invokes async-signal-safe identity, FD, and resource syscalls.
#[allow(unsafe_code)]
pub(crate) fn configure_command(
    command: &mut Command,
    identity: RuntimeIdentity,
    limits: &ResourceLimits,
) -> Result<(), RuntimeError> {
    let identity = prepare_identity(identity);
    let limits = prepare_limits(limits)?;
    let max_fd = max_open_fd();
    unsafe {
        command.as_std_mut().pre_exec(move || {
            // Mark every non-stdio FD close-on-exec so no authority FD leaks across exec,
            // while keeping std::process::Command's internal exec-error pipe intact until exec.
            #[cfg(target_os = "linux")]
            let cloexec_done = {
                const CLOSE_RANGE_CLOEXEC: nix::libc::c_uint = 1 << 2;
                let result = nix::libc::syscall(
                    nix::libc::SYS_close_range,
                    3_u32,
                    u32::MAX,
                    CLOSE_RANGE_CLOEXEC,
                );
                if result == 0 {
                    true
                } else {
                    let error = io::Error::last_os_error();
                    if matches!(
                        error.raw_os_error(),
                        Some(nix::libc::ENOSYS | nix::libc::EINVAL)
                    ) {
                        false
                    } else {
                        return Err(error);
                    }
                }
            };
            #[cfg(not(target_os = "linux"))]
            let cloexec_done = false;
            if !cloexec_done {
                for fd in 3..max_fd {
                    if nix::libc::fcntl(fd, nix::libc::F_SETFD, nix::libc::FD_CLOEXEC) < 0 {
                        let error = io::Error::last_os_error();
                        if error.raw_os_error() != Some(nix::libc::EBADF) {
                            return Err(error);
                        }
                    }
                }
            }
            setpgid(Pid::from_raw(0), Pid::from_raw(0)).map_err(io::Error::from)?;
            apply_limits(&limits)?;
            if let Some(identity) = &identity {
                setgroups(&identity.groups).map_err(io::Error::from)?;
                setgid(identity.gid).map_err(io::Error::from)?;
                setuid(identity.uid).map_err(io::Error::from)?;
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

struct PreparedIdentity {
    uid: Uid,
    gid: Gid,
    groups: Vec<Gid>,
}

struct PreparedLimits {
    memory_bytes: Option<rlim_t>,
    pids: Option<rlim_t>,
}

fn prepare_identity(identity: RuntimeIdentity) -> Option<PreparedIdentity> {
    match identity {
        RuntimeIdentity::Current => None,
        RuntimeIdentity::Unix {
            uid,
            gid,
            supplementary_groups,
        } => Some(PreparedIdentity {
            uid: Uid::from_raw(uid),
            gid: Gid::from_raw(gid),
            groups: supplementary_groups
                .into_iter()
                .map(Gid::from_raw)
                .collect(),
        }),
    }
}

fn prepare_limits(limits: &ResourceLimits) -> Result<PreparedLimits, RuntimeError> {
    let memory_bytes = limits
        .memory_bytes
        .map(rlim_t::try_from)
        .transpose()
        .map_err(|_| RuntimeError::invalid("resource_limits.memory_bytes", "is too large"))?;
    Ok(PreparedLimits {
        memory_bytes,
        pids: limits.pids.map(rlim_t::from),
    })
}

fn apply_limits(limits: &PreparedLimits) -> io::Result<()> {
    if let Some(value) = limits.memory_bytes {
        setrlimit(Resource::RLIMIT_AS, value, value).map_err(io::Error::from)?;
    }
    if let Some(value) = limits.pids {
        setrlimit(Resource::RLIMIT_NPROC, value, value).map_err(io::Error::from)?;
    }
    Ok(())
}

// Signature matches the non-Unix platform stub, which returns None.
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn host_identity(identity: &RuntimeIdentity) -> Option<HostIdentity> {
    Some(match identity {
        RuntimeIdentity::Current => HostIdentity::current(),
        RuntimeIdentity::Unix { uid, gid, .. } => HostIdentity {
            uid: *uid,
            gid: *gid,
        },
    })
}

pub(crate) fn signal_process(pid: u32, signal: ProcessSignal) -> Result<(), RuntimeError> {
    let signal = match signal {
        ProcessSignal::Interrupt => Signal::SIGINT,
        ProcessSignal::Terminate => Signal::SIGTERM,
        ProcessSignal::Kill => Signal::SIGKILL,
        ProcessSignal::Suspend => Signal::SIGSTOP,
        ProcessSignal::Resume => Signal::SIGCONT,
    };
    let pid = i32::try_from(pid).map(Pid::from_raw).map_err(|_| {
        RuntimeError::Backend("process ID is outside the platform range".to_owned())
    })?;
    killpg(pid, signal)
        .map_err(|error| RuntimeError::io("signal local process group", io::Error::from(error)))
}

/// Kill any remaining processes in the child's process group, ignoring an already-empty group.
pub(crate) fn kill_process_group_if_present(pid: u32) -> Result<(), RuntimeError> {
    let current_pid = std::process::id();
    let current_group = u32::try_from(getpgrp().as_raw()).unwrap_or(0);
    if pid <= 1 || pid == current_pid || pid == current_group {
        return Ok(());
    }
    let target = i32::try_from(pid).map(Pid::from_raw).map_err(|_| {
        RuntimeError::Backend("process ID is outside the platform range".to_owned())
    })?;
    match killpg(target, Signal::SIGKILL) {
        Ok(()) | Err(Errno::ESRCH) => Ok(()),
        Err(error) => Err(RuntimeError::io(
            "clean up local process group",
            io::Error::from(error),
        )),
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
pub(crate) fn dup_without_cloexec(file: &std::fs::File) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let fd = unsafe { nix::libc::dup(file.as_raw_fd()) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
