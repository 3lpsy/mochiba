use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use orch_runtime::RuntimeError;
use zeroize::Zeroize;

/// Create a `MFD_CLOEXEC` Linux memfd, write `payload`, rewind to 0, and zeroize `payload`.
#[allow(unsafe_code)]
pub(crate) fn create_memfd(name: &CStr, mut payload: Vec<u8>) -> Result<OwnedFd, RuntimeError> {
    let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if raw_fd < 0 {
        payload.zeroize();
        return Err(RuntimeError::io(
            "create bubblewrap memfd",
            io::Error::last_os_error(),
        ));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut written = 0_usize;
    while written < payload.len() {
        let count = unsafe {
            libc::write(
                fd.as_raw_fd(),
                payload[written..].as_ptr().cast(),
                payload.len() - written,
            )
        };
        if count < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            payload.zeroize();
            return Err(RuntimeError::io("write bubblewrap memfd", error));
        }
        let Ok(step) = usize::try_from(count) else {
            payload.zeroize();
            return Err(RuntimeError::Backend(
                "unexpected negative memfd write count".to_owned(),
            ));
        };
        written += step;
    }
    payload.zeroize();
    if unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_SET) } < 0 {
        return Err(RuntimeError::io(
            "rewind bubblewrap memfd",
            io::Error::last_os_error(),
        ));
    }
    Ok(fd)
}

/// Create an OS pipe with `O_CLOEXEC` on both ends (`(read_end, write_end)`).
#[allow(unsafe_code)]
pub(crate) fn create_pipe_cloexec() -> Result<(OwnedFd, OwnedFd), RuntimeError> {
    let mut fds = [0_i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(RuntimeError::io(
            "create bubblewrap synchronization pipe",
            io::Error::last_os_error(),
        ));
    }
    let read_end = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_end = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    Ok((read_end, write_end))
}
