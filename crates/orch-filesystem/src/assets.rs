use std::fs::File;
use std::io::Write;
use std::path::Path;

use crate::{FileOwner, FilesystemError, sys};

/// Trusted materializer access. Keep this capability outside the harness and UI transport.
pub struct AssetRoot(pub(crate) File);

impl AssetRoot {
    pub fn new(path: &Path) -> Result<Self, FilesystemError> {
        sys::open_root(path).map(Self)
    }

    pub fn ensure_private(&self) -> Result<(), FilesystemError> {
        use std::os::unix::fs::PermissionsExt;
        self.0
            .set_permissions(std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    /// Create a new file without replacing existing content. Returns atomic publication support.
    /// When unnamed temporary files are unavailable, writes use exclusive creation before launch.
    pub fn write_new(&self, path: &str, bytes: &[u8]) -> Result<bool, FilesystemError> {
        if path.is_empty()
            || path.len() > 4_096
            || path.split('/').count() > 64
            || bytes.len() > gatehouse_wire::MAX_ASSET_BYTES
            || path.split('/').any(|part| {
                part.is_empty() || part == "." || part == ".." || part.contains(['\\', '\0'])
            })
        {
            return Err(FilesystemError::Unavailable);
        }
        let mut parts = path.split('/').peekable();
        let mut parent = sys::open(&self.0, "", libc::O_RDONLY | libc::O_DIRECTORY)?;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                match sys::create(&parent, part, bytes, FileOwner::current()) {
                    Ok(_) => return Ok(true),
                    Err(FilesystemError::Unsupported) => {
                        let mut file = sys::exclusive(&parent, part)?;
                        file.write_all(bytes)?;
                        file.sync_all()?;
                        return Ok(false);
                    }
                    Err(error) => return Err(error),
                }
            }
            sys::mkdir_if_missing(&parent, part)?;
            parent = sys::open(&parent, part, libc::O_RDONLY | libc::O_DIRECTORY)?;
        }
        Err(FilesystemError::Unavailable)
    }
}

impl AssetRoot {
    /// Create contained directories with no symlink traversal; optionally require a fresh final entry.
    pub fn directory(&self, path: &str, is_new: bool) -> Result<Self, FilesystemError> {
        self.directory_for_owner(path, is_new, FileOwner::current())
    }

    /// Create contained directories, handing off ownership only on freshly created entries.
    pub(crate) fn directory_for_owner(
        &self,
        path: &str,
        is_new: bool,
        owner: FileOwner,
    ) -> Result<Self, FilesystemError> {
        if path.is_empty()
            || path.len() > 4096
            || path.split('/').count() > 64
            || path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".." || p.contains(['\\', '\0']))
        {
            return Err(FilesystemError::Unavailable);
        }
        let mut parts = path.split('/').peekable();
        let mut parent = sys::open(&self.0, "", libc::O_RDONLY | libc::O_DIRECTORY)?;
        while let Some(part) = parts.next() {
            let created = if parts.peek().is_none() && is_new {
                sys::mkdir_exclusive(&parent, part)?;
                true
            } else {
                sys::mkdir_if_missing(&parent, part)?
            };
            parent = sys::open(&parent, part, libc::O_RDONLY | libc::O_DIRECTORY)?;
            if created {
                owner.ensure_fd(&parent)?;
            }
        }
        Ok(Self(parent))
    }
    pub fn identity(&self) -> Result<(u64, u64), FilesystemError> {
        use std::os::unix::fs::MetadataExt;
        let metadata = self.0.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }
}
