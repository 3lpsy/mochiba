// PTY setup and async descriptor I/O are the Unix syscall boundary.
#![allow(unsafe_code)]
use std::{
    fs::File,
    io,
    os::fd::AsRawFd,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{ProcessSignal, PtySession, RuntimeError};
use tokio::{
    io::unix::AsyncFd,
    process::{Child, Command},
    sync::Mutex,
};

pub(crate) struct PtyCore {
    master: StdMutex<Option<Arc<AsyncFd<File>>>>,
    child: Mutex<Child>,
    pid: i32,
    is_closed: AtomicBool,
}

impl PtyCore {
    pub(crate) fn open_pair(columns: u16, rows: u16) -> io::Result<(File, File)> {
        ensure_size(columns, rows)?;
        let pty = nix::pty::openpty(
            Some(&nix::pty::Winsize {
                ws_row: rows,
                ws_col: columns,
                ws_xpixel: 0,
                ws_ypixel: 0,
            }),
            None,
        )
        .map_err(io::Error::from)?;
        let master = File::from(pty.master);
        let slave = File::from(pty.slave);
        for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        if unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((master, slave))
    }

    pub(crate) fn spawn_configured(master: File, mut command: Command) -> io::Result<Self> {
        let master = Arc::new(AsyncFd::new(master)?);
        let child = command.spawn()?;
        let pid = i32::try_from(child.id().ok_or(io::ErrorKind::NotFound)?)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Self {
            master: StdMutex::new(Some(master)),
            child: Mutex::new(child),
            pid,
            is_closed: AtomicBool::new(false),
        })
    }

    fn master_fd(&self) -> io::Result<Arc<AsyncFd<File>>> {
        self.master
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))
    }

    pub(crate) async fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let Ok(master) = self.master_fd() else {
            return Ok(None);
        };
        loop {
            let mut ready = master.readable().await?;
            if let Ok(result) = ready.try_io(|fd| {
                let mut bytes = vec![0u8; 4096];
                let size = unsafe {
                    libc::read(
                        fd.get_ref().as_raw_fd(),
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                    )
                };
                if size < 0 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() == Some(libc::EIO) {
                        return Ok(None);
                    }
                    return Err(error);
                }
                if size == 0 {
                    return Ok(None);
                }
                bytes.truncate(usize::try_from(size).map_err(|_| io::ErrorKind::InvalidData)?);
                Ok(Some(bytes))
            }) {
                return result;
            }
        }
    }

    pub(crate) async fn input(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > 4096 || self.is_closed.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let master = self.master_fd()?;
        let mut offset = 0;
        while offset < bytes.len() {
            let mut ready = master.writable().await?;
            if let Ok(result) = ready.try_io(|fd| {
                let n = unsafe {
                    libc::write(
                        fd.get_ref().as_raw_fd(),
                        bytes[offset..].as_ptr().cast(),
                        bytes.len() - offset,
                    )
                };
                if n < 0 {
                    return Err(io::Error::last_os_error());
                }
                usize::try_from(n).map_err(|_| io::ErrorKind::InvalidData.into())
            }) {
                let n = result?;
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                offset += n;
            }
        }
        Ok(())
    }

    pub(crate) fn resize(&self, columns: u16, rows: u16) -> io::Result<()> {
        ensure_size(columns, rows)?;
        let size = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let master = self.master_fd()?;
        if unsafe {
            libc::ioctl(
                master.get_ref().as_raw_fd(),
                libc::TIOCSWINSZ,
                &raw const size,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn signal(&self, signal: ProcessSignal) -> io::Result<()> {
        if self.is_closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let sig = match signal {
            ProcessSignal::Interrupt => libc::SIGINT,
            ProcessSignal::Terminate => libc::SIGTERM,
            ProcessSignal::Kill => libc::SIGKILL,
            ProcessSignal::Suspend => libc::SIGSTOP,
            ProcessSignal::Resume => libc::SIGCONT,
        };
        if unsafe { libc::kill(-self.pid, sig) } < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) async fn close(&self) -> io::Result<()> {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut child = self.child.lock().await;
            // Signal once while the unreaped child still reserves the process-group ID.
            if !self.is_closed.swap(true, Ordering::SeqCst)
                && unsafe { libc::kill(-self.pid, libc::SIGKILL) } < 0
            {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    self.is_closed.store(false, Ordering::SeqCst);
                    return Err(error);
                }
            }
            child.wait().await?;
            if let Ok(mut guard) = self.master.lock() {
                guard.take();
            }
            Ok(())
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}

impl Drop for PtyCore {
    fn drop(&mut self) {
        if !self.is_closed.load(Ordering::SeqCst) {
            unsafe {
                libc::kill(-self.pid, libc::SIGKILL);
            }
        }
    }
}

pub(crate) fn ensure_size(columns: u16, rows: u16) -> io::Result<()> {
    if columns == 0 || rows == 0 || columns > 500 || rows > 500 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

#[async_trait]
impl PtySession for PtyCore {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError> {
        PtyCore::read(self)
            .await
            .map(|opt| opt.map(Bytes::from))
            .map_err(|error| RuntimeError::io("read pty", error))
    }

    async fn write(&self, data: &[u8]) -> Result<(), RuntimeError> {
        PtyCore::input(self, data)
            .await
            .map_err(|error| RuntimeError::io("write pty", error))
    }

    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError> {
        PtyCore::resize(self, columns, rows).map_err(|error| RuntimeError::io("resize pty", error))
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        PtyCore::signal(self, signal).map_err(|error| RuntimeError::io("signal pty", error))
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        PtyCore::close(self)
            .await
            .map_err(|error| RuntimeError::io("close pty", error))
    }
}
