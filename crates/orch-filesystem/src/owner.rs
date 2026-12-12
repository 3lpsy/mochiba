use std::fs::File;
use std::os::unix::fs::MetadataExt;

use nix::errno::Errno;
use nix::unistd::{Gid, Uid, fchown, getegid, geteuid};

use crate::FilesystemError;

const CAP_FOWNER_BIT: u64 = 1 << 3;

/// Validated host Unix owner applied to newly created file descriptors before publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileOwner {
    pub uid: u32,
    pub gid: u32,
}

impl FileOwner {
    /// Return the daemon's current effective UID and GID.
    pub fn current() -> Self {
        Self {
            uid: geteuid().as_raw(),
            gid: getegid().as_raw(),
        }
    }

    /// True when this owner matches the daemon's current effective UID and GID.
    pub fn is_current(self) -> bool {
        self == Self::current()
    }

    /// Hand off ownership on a single newly created descriptor before atomic publication.
    pub(crate) fn ensure_fd(self, file: &File) -> Result<(), FilesystemError> {
        let metadata = file.metadata()?;
        if metadata.uid() == self.uid && metadata.gid() == self.gid {
            return Ok(());
        }
        if let Err(errno) = fchown(
            file,
            Some(Uid::from_raw(self.uid)),
            Some(Gid::from_raw(self.gid)),
        ) {
            return Err(map_fchown_error(errno));
        }
        // Confirm the descriptor now carries the exact target owner before publication.
        let updated = file.metadata()?;
        if updated.uid() != self.uid || updated.gid() != self.gid {
            return Err(FilesystemError::Unsupported);
        }
        Ok(())
    }

    /// True when `linkat` on an unnamed `O_TMPFILE` owned by `self` will not hit protected-hardlinks.
    pub(crate) fn is_linkat_publish_supported(self) -> bool {
        if self.uid == geteuid().as_raw() {
            return true;
        }
        is_effective_cap_set(CAP_FOWNER_BIT)
    }

    /// Probe unnamed `O_TMPFILE` creation and ownership handoff without touching directory entries.
    pub(crate) fn is_tmpfile_handoff_supported(self, root: &File) -> Result<bool, FilesystemError> {
        if !self.is_linkat_publish_supported() {
            return Ok(false);
        }
        let file = match crate::sys::temporary(root) {
            Ok(file) => file,
            Err(FilesystemError::Unsupported) => return Ok(false),
            Err(error) => return Err(error),
        };
        match self.ensure_fd(&file) {
            Ok(()) => Ok(true),
            Err(FilesystemError::Unsupported) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn map_fchown_error(errno: Errno) -> FilesystemError {
    tracing::warn!(
        operation = "fchown",
        errno = errno as i32,
        "workspace descriptor ownership handoff failed"
    );
    match errno {
        Errno::EPERM | Errno::EINVAL | Errno::ENOSYS | Errno::EOPNOTSUPP | Errno::EROFS => {
            FilesystemError::Unsupported
        }
        _ => std::io::Error::from(errno).into(),
    }
}

fn is_effective_cap_set(mask: u64) -> bool {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return false;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("CapEff:"))
        .and_then(|value| u64::from_str_radix(value.trim(), 16).ok())
        .is_some_and(|caps| caps & mask == mask)
}
