#![allow(unsafe_code)]
use crate::{FileOwner, FilesystemError, sys};
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::Write,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

const STALE_CHUNKED_TTL: Duration = Duration::from_hours(1);

pub(crate) struct PrivateStaging(Arc<File>);

impl PrivateStaging {
    pub(crate) fn new(path: &Path) -> Result<Self, FilesystemError> {
        let root = sys::open_root(path)?;
        let metadata = root.metadata()?;
        // Reject group/other bits and sticky/special bits so staging stays daemon-only.
        if metadata.uid() != FileOwner::current().uid || metadata.mode() & 0o7077 != 0 {
            return Err(FilesystemError::Unauthorized);
        }
        sweep_stale_chunked(&root, FileOwner::current().uid);
        Ok(Self(Arc::new(root)))
    }

    pub(crate) fn root(&self) -> &File {
        &self.0
    }

    pub(crate) fn is_same_mount(&self, directory: &File) -> Result<bool, FilesystemError> {
        crate::mount::is_same_mount(&self.0, directory)
    }

    /// Create an exclusive daemon-private temp file paired with an owned RAII unlink guard.
    pub(crate) fn create_owned_temp(
        &self,
        prefix: &str,
    ) -> Result<(File, OwnedPrivateName), FilesystemError> {
        let temporary_name = format!("{prefix}-{}", gatehouse_wire::RequestId::new());
        let file = sys::exclusive(&self.0, &temporary_name)?;
        let guard = OwnedPrivateName {
            root: Arc::clone(&self.0),
            name: Some(CString::new(temporary_name).map_err(|_| FilesystemError::Unavailable)?),
        };
        Ok((file, guard))
    }

    /// Probe whether the daemon can hand off a staged FD to `owner` without touching the workspace.
    pub(crate) fn is_handoff_supported(&self, owner: FileOwner) -> Result<bool, FilesystemError> {
        if owner.is_current() {
            return Ok(true);
        }
        let (file, mut temporary) = self.create_owned_temp(".owner-probe")?;
        let supported = match owner.ensure_fd(&file) {
            Ok(()) => true,
            Err(FilesystemError::Unsupported) => false,
            Err(error) => return Err(error),
        };
        temporary.remove()?;
        Ok(supported)
    }

    pub(crate) fn create(
        &self,
        parent: &File,
        name: &str,
        bytes: &[u8],
        owner: FileOwner,
    ) -> Result<File, FilesystemError> {
        self.create_with_mode(parent, name, bytes, 0o600, owner)
    }

    pub(crate) fn create_with_mode(
        &self,
        parent: &File,
        name: &str,
        bytes: &[u8],
        mode: u32,
        owner: FileOwner,
    ) -> Result<File, FilesystemError> {
        use std::os::unix::fs::PermissionsExt;
        let (mut file, mut temporary) = self.create_owned_temp(".upload")?;
        file.write_all(bytes)?;
        file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
        owner.ensure_fd(&file)?;
        file.sync_all()?;
        let source = temporary.as_cstr()?;
        match sys::publish_exclusive(&self.0, source, parent, name) {
            Ok(()) => {
                temporary.disarm();
                Ok(file)
            }
            Err(FilesystemError::Unsupported) if owner.is_linkat_publish_supported() => {
                sys::publish(&file, parent, name)?;
                temporary.remove()?;
                Ok(file)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn replace(
        &self,
        parent: &File,
        name: &str,
        bytes: &[u8],
        mode: u32,
        owner: FileOwner,
        ensure_current: impl FnOnce() -> Result<(), FilesystemError>,
    ) -> Result<File, FilesystemError> {
        use std::os::unix::fs::PermissionsExt as _;
        let (mut file, mut temporary) = self.create_owned_temp(".edit")?;
        file.write_all(bytes)?;
        file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
        owner.ensure_fd(&file)?;
        file.sync_all()?;
        ensure_current()?;
        sys::replace(&self.0, temporary.as_cstr()?, parent, name)?;
        temporary.disarm();
        Ok(file)
    }

    /// Stage a new directory privately, assign `owner`, and publish without overwriting.
    pub(crate) fn mkdir(
        &self,
        parent: &File,
        name: &str,
        owner: FileOwner,
    ) -> Result<File, FilesystemError> {
        let temporary_name = format!(".mkdir-{}", gatehouse_wire::RequestId::new());
        nix::sys::stat::mkdirat(
            self.0.as_ref(),
            temporary_name.as_str(),
            nix::sys::stat::Mode::S_IRWXU,
        )
        .map_err(std::io::Error::from)?;
        let mut temporary = PrivateDirectory {
            root: &self.0,
            name: Some(
                CString::new(temporary_name.clone()).map_err(|_| FilesystemError::Unavailable)?,
            ),
        };
        let directory = sys::open(&self.0, &temporary_name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        owner.ensure_fd(&directory)?;
        directory.sync_all()?;
        let source = temporary
            .name
            .as_deref()
            .ok_or(FilesystemError::Unavailable)?;
        sys::publish_exclusive(&self.0, source, parent, name)?;
        temporary.name = None;
        Ok(directory)
    }
}

/// Owned RAII guard that unlinks a daemon-private staged file unless disarmed after publication.
pub(crate) struct OwnedPrivateName {
    root: Arc<File>,
    name: Option<CString>,
}

impl OwnedPrivateName {
    pub(crate) fn as_cstr(&self) -> Result<&CStr, FilesystemError> {
        self.name.as_deref().ok_or(FilesystemError::Unavailable)
    }

    pub(crate) fn disarm(&mut self) {
        self.name = None;
    }

    pub(crate) fn remove(&mut self) -> Result<(), FilesystemError> {
        let Some(name) = &self.name else {
            return Ok(());
        };
        // Cleanup resolves only inside the trusted daemon directory, never the workspace.
        if unsafe { libc::unlinkat(self.root.as_raw_fd(), name.as_ptr(), 0) } < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        self.name = None;
        Ok(())
    }
}

impl Drop for OwnedPrivateName {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

fn sweep_stale_chunked(root: &File, daemon_uid: u32) {
    let cutoff = SystemTime::now()
        .checked_sub(STALE_CHUNKED_TTL)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let Ok(entries) = std::fs::read_dir(format!("/proc/self/fd/{}", root.as_raw_fd())) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.starts_with(".chunked-") {
            continue;
        }
        let Ok(fd) = sys::open(root, &name, libc::O_PATH | libc::O_NOFOLLOW) else {
            continue;
        };
        let Ok(meta) = fd.metadata() else {
            continue;
        };
        if meta.is_file()
            && meta.uid() == daemon_uid
            && meta.modified().is_ok_and(|m| m <= cutoff)
            && let Ok(cname) = CString::new(name)
        {
            let _ = unsafe { libc::unlinkat(root.as_raw_fd(), cname.as_ptr(), 0) };
        }
    }
}

struct PrivateDirectory<'a> {
    root: &'a File,
    name: Option<CString>,
}

impl PrivateDirectory<'_> {
    fn remove(&mut self) -> Result<(), FilesystemError> {
        let Some(name) = &self.name else {
            return Ok(());
        };
        // Cleanup removes only the private staged directory, never a workspace path.
        nix::unistd::unlinkat(
            self.root,
            name.as_c_str(),
            nix::unistd::UnlinkatFlags::RemoveDir,
        )
        .map_err(std::io::Error::from)?;
        self.name = None;
        Ok(())
    }
}

impl Drop for PrivateDirectory<'_> {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}
