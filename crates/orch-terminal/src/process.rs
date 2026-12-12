// PTY setup and pre_exec setsid/TIOCSCTTY are the Unix syscall boundary.
#![allow(unsafe_code)]
use std::{io, path::Path, process::Stdio};

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{ProcessSignal, PtySession, RuntimeError, RuntimeIdentity};
use tokio::process::Command;

use crate::pty_core::PtyCore;

pub struct Terminal {
    core: PtyCore,
}

impl Terminal {
    pub fn open(
        workspace: &Path,
        home: &Path,
        identity: &RuntimeIdentity,
        columns: u16,
        rows: u16,
    ) -> io::Result<Self> {
        Self::open_command(workspace, home, identity, columns, rows, None)
    }

    pub fn open_command(
        workspace: &Path,
        home: &Path,
        identity: &RuntimeIdentity,
        columns: u16,
        rows: u16,
        command_argv: Option<&[String]>,
    ) -> io::Result<Self> {
        if !workspace.is_absolute() || !home.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        ensure_non_root_identity(identity)?;
        let (master, slave) = PtyCore::open_pair(columns, rows)?;
        let (program, args): (&str, Vec<&str>) = match command_argv {
            Some([prog, rest @ ..]) => (prog.as_str(), rest.iter().map(String::as_str).collect()),
            Some([]) => return Err(io::ErrorKind::InvalidInput.into()),
            None => ("/bin/sh", vec!["-i"]),
        };
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(workspace)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8")
            .env("SHELL", "/bin/sh")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .kill_on_drop(true);
        let identity = identity.clone();
        // The child creates its own controlling terminal and drops to the assigned identity.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if let RuntimeIdentity::Unix {
                    uid,
                    gid,
                    supplementary_groups,
                } = &identity
                {
                    if libc::geteuid() == 0 {
                        if libc::setgroups(
                            supplementary_groups.len(),
                            supplementary_groups.as_ptr(),
                        ) < 0
                            || libc::setgid(*gid) < 0
                            || libc::setuid(*uid) < 0
                        {
                            return Err(io::Error::last_os_error());
                        }
                    } else if libc::geteuid() != *uid || libc::getegid() != *gid {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                }
                Ok(())
            });
        }
        Ok(Self {
            core: PtyCore::spawn_configured(master, command)?,
        })
    }

    pub async fn read(&self) -> io::Result<Option<Vec<u8>>> {
        self.core.read().await
    }

    pub async fn input(&self, bytes: &[u8]) -> io::Result<()> {
        self.core.input(bytes).await
    }

    pub fn resize(&self, columns: u16, rows: u16) -> io::Result<()> {
        self.core.resize(columns, rows)
    }

    pub fn signal(&self, signal: ProcessSignal) -> io::Result<()> {
        self.core.signal(signal)
    }

    pub async fn close(&self) -> io::Result<()> {
        self.core.close().await
    }
}

#[async_trait]
impl PtySession for Terminal {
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

fn ensure_non_root_identity(identity: &RuntimeIdentity) -> io::Result<()> {
    if let RuntimeIdentity::Unix {
        uid,
        gid,
        supplementary_groups,
    } = identity
        && !nix::unistd::Uid::effective().is_root()
    {
        let mut actual: Vec<u32> = nix::unistd::getgroups()
            .map_err(io::Error::from)?
            .into_iter()
            .map(nix::unistd::Gid::as_raw)
            .collect();
        let mut expected = supplementary_groups.clone();
        actual.sort_unstable();
        expected.sort_unstable();
        if nix::unistd::Uid::effective().as_raw() != *uid
            || nix::unistd::Gid::effective().as_raw() != *gid
            || actual != expected
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}
