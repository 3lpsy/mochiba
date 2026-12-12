#![allow(unsafe_code)]

use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::{FileOwner, FilesystemError};

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

pub fn open(root: &File, path: &str, flags: i32) -> Result<File, FilesystemError> {
    let path = CString::new(if path.is_empty() { "." } else { path })
        .map_err(|_| FilesystemError::Unavailable)?;
    let how = OpenHow {
        flags: u64::try_from(flags | libc::O_CLOEXEC).map_err(|_| FilesystemError::Unsupported)?,
        mode: 0,
        // NO_XDEV, NO_MAGICLINKS, NO_SYMLINKS, BENEATH.
        resolve: 0x01 | 0x02 | 0x04 | 0x08,
    };
    // The live root FD anchors resolution; all pointers remain valid through the call.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            path.as_ptr(),
            &raw const how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    let fd = i32::try_from(fd).map_err(|_| FilesystemError::Unsupported)?;
    if fd < 0 {
        return Err(failure("openat2"));
    }
    // Successful openat2 returns a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn open_root(path: &Path) -> Result<File, FilesystemError> {
    let path =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| FilesystemError::Unavailable)?;
    let how = OpenHow {
        flags: u64::try_from(libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .map_err(|_| FilesystemError::Unsupported)?,
        mode: 0,
        resolve: 0x02 | 0x04,
    };
    // Reject symlinks in every root component, including ancestors swapped after authorization.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            path.as_ptr(),
            &raw const how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    let fd = i32::try_from(fd).map_err(|_| FilesystemError::Unsupported)?;
    if fd < 0 {
        return Err(failure("openat2"));
    }
    // The descriptor is new and uniquely owned.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn temporary(parent: &File) -> Result<File, FilesystemError> {
    // O_TMPFILE creates an unnamed inode that cannot be replaced by the harness.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(failure("openat_tmpfile"));
    }
    // The descriptor is new and uniquely owned.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn create(
    parent: &File,
    name: &str,
    bytes: &[u8],
    owner: FileOwner,
) -> Result<File, FilesystemError> {
    create_with_mode(parent, name, bytes, 0o600, owner)
}

pub fn create_with_mode(
    parent: &File,
    name: &str,
    bytes: &[u8],
    mode: u32,
    owner: FileOwner,
) -> Result<File, FilesystemError> {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    if !owner.is_linkat_publish_supported() {
        return Err(FilesystemError::Unsupported);
    }
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    let mut file = temporary(parent)?;
    file.write_all(bytes)?;
    file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
    owner.ensure_fd(&file)?;
    file.sync_all()?;
    publish(
        &file,
        parent,
        name.to_str().map_err(|_| FilesystemError::Unavailable)?,
    )?;
    Ok(file)
}

pub fn publish(file: &File, parent: &File, name: &str) -> Result<(), FilesystemError> {
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .map_err(|_| FilesystemError::Unavailable)?;
    // Following this kernel-owned FD link supports unprivileged O_TMPFILE publication.
    // linkat fails atomically if a target already exists and never overwrites it.
    let result = unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            source.as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    };
    if result < 0 {
        return Err(failure("linkat_publish"));
    }
    Ok(())
}

pub fn mkdir_if_missing(parent: &File, name: &str) -> Result<bool, FilesystemError> {
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    // The pinned parent owns name resolution; existing entries are opened with containment later.
    let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EEXIST) {
            return Ok(false);
        }
        return Err(error.into());
    }
    Ok(true)
}

pub fn exclusive(parent: &File, name: &str) -> Result<File, FilesystemError> {
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    // O_EXCL prevents replacement or symlink following even if the final name changes concurrently.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o600,
        )
    };
    if fd < 0 {
        return Err(failure("openat_exclusive"));
    }
    // Successful openat transfers a fresh descriptor to File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Atomically move a staged file into `parent/name` without overwriting existing entries.
pub fn publish_exclusive(
    source_root: &File,
    source: &std::ffi::CStr,
    parent: &File,
    name: &str,
) -> Result<(), FilesystemError> {
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    // RENAME_NOREPLACE avoids hardlink ownership checks and never replaces existing entries.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            source_root.as_raw_fd(),
            source.as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
        ) {
            return Err(FilesystemError::Unsupported);
        }
        return Err(failure_from("renameat2_publish", error));
    }
    Ok(())
}

pub fn replace(
    source_root: &File,
    source: &std::ffi::CStr,
    parent: &File,
    name: &str,
) -> Result<(), FilesystemError> {
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    // Source names live only in daemon-private storage; destination resolution uses the pinned parent.
    if unsafe {
        libc::renameat(
            source_root.as_raw_fd(),
            source.as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
        )
    } < 0
    {
        return Err(failure("renameat_replace"));
    }
    Ok(())
}

fn failure(operation: &'static str) -> FilesystemError {
    failure_from(operation, std::io::Error::last_os_error())
}

fn failure_from(operation: &'static str, error: std::io::Error) -> FilesystemError {
    if !matches!(error.raw_os_error(), Some(libc::EEXIST | libc::ENOENT)) {
        tracing::warn!(operation, errno = error.raw_os_error(), error_kind = ?error.kind(), "workspace filesystem syscall failed");
    }
    error.into()
}

pub fn mkdir_exclusive(parent: &File, name: &str) -> Result<(), FilesystemError> {
    let name = CString::new(name).map_err(|_| FilesystemError::Unavailable)?;
    // Existing entries are never adopted when allocating a new managed placement.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
        return Err(failure("mkdirat_exclusive"));
    }
    Ok(())
}
