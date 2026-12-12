// PTY setup and pre_exec hardening are the Unix syscall boundary.
#![allow(unsafe_code)]
use std::{io, os::fd::RawFd, path::Path, process::Stdio};

use async_trait::async_trait;
use bytes::Bytes;
use nix::sys::resource::{Resource, getrlimit, rlim_t, setrlimit};
use orch_runtime::{ProcessSignal, PtySession, RuntimeError};
use tokio::process::Command;

use crate::pty_core::PtyCore;

const FALLBACK_MAX_FD_LIMIT: i32 = 1_048_576;
const FALLBACK_MIN_FD_LIMIT: i32 = 1_024;

/// Hardening options applied in `pre_exec` when spawning a host-side PTY child.
#[derive(Debug, Clone, Default)]
pub struct PtyHardeningOptions {
    pub keep_fds: Vec<RawFd>,
    pub memory_bytes: Option<u64>,
    pub pids: Option<u32>,
    pub no_new_privs: bool,
}

/// Host-side PTY child wrapper used by container and sandbox runtimes.
pub struct HostPtyProcess {
    core: PtyCore,
}

impl HostPtyProcess {
    pub fn spawn(
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        columns: u16,
        rows: u16,
    ) -> io::Result<Self> {
        Self::spawn_inner(program, args, env, cwd, columns, rows, None)
    }

    pub fn spawn_hardened(
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        columns: u16,
        rows: u16,
        options: PtyHardeningOptions,
    ) -> io::Result<Self> {
        Self::spawn_inner(program, args, env, cwd, columns, rows, Some(options))
    }

    fn spawn_inner(
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        columns: u16,
        rows: u16,
        hardening: Option<PtyHardeningOptions>,
    ) -> io::Result<Self> {
        if let Some(dir) = cwd
            && !dir.is_absolute()
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let prepared = hardening.map(PreparedHardening::from_options).transpose()?;
        let (master, slave) = PtyCore::open_pair(columns, rows)?;
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .kill_on_drop(true);
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        for (key, value) in env {
            command.env(key, value);
        }
        // Attach the child to the allocated PTY slave and apply optional hardening syscalls.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if let Some(opts) = &prepared {
                    opts.apply_in_child()?;
                }
                Ok(())
            });
        }
        Ok(Self {
            core: PtyCore::spawn_configured(master, command)?,
        })
    }
}

struct PreparedHardening {
    keep_fds: Vec<RawFd>,
    memory_bytes: Option<rlim_t>,
    pids: Option<rlim_t>,
    no_new_privs: bool,
    max_fd: i32,
}

impl PreparedHardening {
    fn from_options(options: PtyHardeningOptions) -> io::Result<Self> {
        let memory_bytes = options
            .memory_bytes
            .map(rlim_t::try_from)
            .transpose()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let pids = options.pids.map(rlim_t::from);
        let max_fd = getrlimit(Resource::RLIMIT_NOFILE)
            .ok()
            .and_then(|(soft, _)| i32::try_from(soft).ok())
            .map_or(FALLBACK_MAX_FD_LIMIT, |limit| {
                limit.clamp(FALLBACK_MIN_FD_LIMIT, FALLBACK_MAX_FD_LIMIT)
            });
        Ok(Self {
            keep_fds: options.keep_fds,
            memory_bytes,
            pids,
            no_new_privs: options.no_new_privs,
            max_fd,
        })
    }

    fn apply_in_child(&self) -> io::Result<()> {
        // Mark every non-stdio FD close-on-exec, then clear CLOEXEC only on explicit keep_fds.
        #[cfg(target_os = "linux")]
        let cloexec_done = {
            const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
            let result = unsafe {
                libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, CLOSE_RANGE_CLOEXEC)
            };
            if result == 0 {
                true
            } else {
                let error = io::Error::last_os_error();
                if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL)) {
                    false
                } else {
                    return Err(error);
                }
            }
        };
        #[cfg(not(target_os = "linux"))]
        let cloexec_done = false;
        if !cloexec_done {
            for fd in 3..self.max_fd {
                if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() != Some(libc::EBADF) {
                        return Err(error);
                    }
                }
            }
        }
        for &fd in &self.keep_fds {
            if fd >= 3 {
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
                if flags < 0 {
                    return Err(io::Error::last_os_error());
                }
                if unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        if let Some(value) = self.memory_bytes {
            setrlimit(Resource::RLIMIT_AS, value, value).map_err(io::Error::from)?;
        }
        if let Some(value) = self.pids {
            setrlimit(Resource::RLIMIT_NPROC, value, value).map_err(io::Error::from)?;
        }
        #[cfg(target_os = "linux")]
        if self.no_new_privs && unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[async_trait]
impl PtySession for HostPtyProcess {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError> {
        PtySession::read(&self.core).await
    }

    async fn write(&self, data: &[u8]) -> Result<(), RuntimeError> {
        PtySession::write(&self.core, data).await
    }

    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError> {
        PtySession::resize(&self.core, columns, rows).await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        PtySession::signal(&self.core, signal).await
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        PtySession::close(&self.core).await
    }
}
