#![allow(unsafe_code)]
use crate::FilesystemError;
use std::{fs::File, os::fd::AsRawFd};

pub(crate) fn is_same_mount(first: &File, second: &File) -> Result<bool, FilesystemError> {
    // Equal devices can still be separate bind mounts, where linkat and renameat return EXDEV.
    Ok(
        matches!((mount_id(first)?, mount_id(second)?), (Some(first), Some(second)) if first == second),
    )
}

fn mount_id(file: &File) -> Result<Option<u64>, FilesystemError> {
    let mut metadata = std::mem::MaybeUninit::<libc::statx>::zeroed();
    // AT_EMPTY_PATH queries the pinned descriptor without resolving a workspace path again.
    let result = unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_MNT_ID,
            metadata.as_mut_ptr(),
        )
    };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EPERM)
        ) {
            return Ok(None);
        }
        return Err(error.into());
    }
    // statx initialized this structure on success; older kernels may omit the requested field.
    let metadata = unsafe { metadata.assume_init() };
    Ok((metadata.stx_mask & libc::STATX_MNT_ID != 0).then_some(metadata.stx_mnt_id))
}
