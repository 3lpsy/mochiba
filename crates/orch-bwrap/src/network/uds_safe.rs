use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use orch_runtime::RuntimeError;
use tokio::net::UnixStream;

use crate::config::SUN_LEN_BUDGET;

pub(super) fn create_private_dir(path: &Path, op: &'static str) -> Result<(), RuntimeError> {
    std::fs::create_dir_all(path).map_err(|e| RuntimeError::io(op, e))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| RuntimeError::io(op, e))
}

pub(super) fn create_bridge_mountpoint(host_socket_dir: &Path) -> Result<(), RuntimeError> {
    let placeholder = host_socket_dir.join("net-bridge");
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&placeholder)
        .map_err(|e| RuntimeError::io("create net-bridge mountpoint", e))?;
    std::fs::set_permissions(&placeholder, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| RuntimeError::io("chmod net-bridge mountpoint", e))
}

pub(super) fn ensure_sun_len(path: &Path) -> Result<(), RuntimeError> {
    let len = path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("bwrap.state_dir", "must be valid UTF-8"))?
        .len();
    if len > SUN_LEN_BUDGET {
        return Err(RuntimeError::invalid(
            "bwrap.state_dir",
            "UDS bridge socket path exceeds SUN_LEN budget",
        ));
    }
    Ok(())
}

/// Open the inbound UDS directory without following symlinks.
#[allow(unsafe_code)]
pub(super) fn open_dir_no_follow(dir: &Path) -> Result<OwnedFd, RuntimeError> {
    let raw = dir
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("bwrap.state_dir", "must be valid UTF-8"))?;
    let c_path = CString::new(raw)
        .map_err(|_| RuntimeError::invalid("bwrap.state_dir", "contains NUL byte"))?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(RuntimeError::io(
            "open inbound UDS directory",
            io::Error::last_os_error(),
        ));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Connect to a socket inside `dir_fd` strictly without following symlinks (`O_PATH | O_NOFOLLOW` + `fstat` `S_IFSOCK`).
#[allow(unsafe_code)]
pub(super) async fn connect_uds_no_follow(
    dir_fd: &OwnedFd,
    sock_name: &str,
) -> io::Result<UnixStream> {
    let c_name =
        CString::new(sock_name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let pfd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if pfd < 0 {
        return Err(io::Error::last_os_error());
    }
    let path_fd = unsafe { OwnedFd::from_raw_fd(pfd) };
    let mut stat_buf: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(path_fd.as_raw_fd(), &raw mut stat_buf) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let is_socket = (stat_buf.st_mode & libc::S_IFMT) == libc::S_IFSOCK;
    let expected_uid = unsafe { libc::geteuid() };
    if !is_socket || stat_buf.st_uid != expected_uid {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    // Pin the verified socket inode via /proc/self/fd/<fd> so renames/symlinks cannot hijack connect().
    let proc_path = format!("/proc/self/fd/{}", path_fd.as_raw_fd());
    let stream = UnixStream::connect(&proc_path).await;
    drop(path_fd);
    stream
}
