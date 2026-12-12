use crate::ServerError;
use std::{fs, path::Path};

const PREFIX: &str = "workspace-artifacts-v1-";
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    version: u8,
    instance: gatehouse_wire::RequestId,
}

pub struct CacheDirectory {
    directory: tempfile::TempDir,
    #[cfg(unix)]
    _lock: nix::fcntl::Flock<fs::File>,
}
impl CacheDirectory {
    pub fn path(&self) -> &Path {
        self.directory.path()
    }
    pub fn create(root: &Path) -> Result<Self, ServerError> {
        #[cfg(unix)]
        {
            create(root)
        }
        #[cfg(not(unix))]
        {
            let _ = root;
            Err(ServerError::Unavailable)
        }
    }
}
#[cfg(unix)]
fn create(root: &Path) -> Result<CacheDirectory, ServerError> {
    use std::{
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let root = orch_workspace_git::ensure_private_cache(root).map_err(|_| ServerError::Invalid)?;
    sweep(&root)?;
    let directory = tempfile::Builder::new()
        .prefix(PREFIX)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&root)
        .map_err(|_| ServerError::Unavailable)?;
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.path().join(".lock"))
        .map_err(|_| ServerError::Unavailable)?;
    let lock = nix::fcntl::Flock::lock(lock_file, nix::fcntl::FlockArg::LockExclusiveNonblock)
        .map_err(|_| ServerError::Unavailable)?;
    let owner = Owner {
        version: 1,
        instance: gatehouse_wire::RequestId::new(),
    };
    let mut marker = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.path().join(".owner.json"))
        .map_err(|_| ServerError::Unavailable)?;
    marker
        .write_all(&serde_json::to_vec(&owner).map_err(|_| ServerError::Invalid)?)
        .map_err(|_| ServerError::Unavailable)?;
    marker.sync_all().map_err(|_| ServerError::Unavailable)?;
    Ok(CacheDirectory {
        directory,
        _lock: lock,
    })
}
#[cfg(unix)]
fn sweep(root: &Path) -> Result<(), ServerError> {
    let entries = fs::read_dir(root).map_err(|_| ServerError::Unavailable)?;
    for entry in entries {
        let entry = entry.map_err(|_| ServerError::Unavailable)?;
        if entry
            .file_name()
            .to_str()
            .is_none_or(|name| !name.starts_with(PREFIX))
        {
            continue;
        }
        reap(&entry.path());
    }
    Ok(())
}
#[cfg(unix)]
fn reap(path: &Path) {
    use gatehouse_wire::EnsureValid;
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let Ok(directory) = fs::symlink_metadata(path) else {
        return;
    };
    if !directory.is_dir() || !is_private(&directory) {
        return;
    }
    let open = |name| {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(path.join(name))
    };
    let Ok(lock) = open(".lock") else {
        return;
    };
    if !lock.metadata().is_ok_and(|m| m.is_file() && is_private(&m)) {
        return;
    }
    let Ok(_lock) = nix::fcntl::Flock::lock(lock, nix::fcntl::FlockArg::LockExclusiveNonblock)
    else {
        return;
    };
    let Ok(marker) = open(".owner.json") else {
        return;
    };
    if !marker
        .metadata()
        .is_ok_and(|m| m.is_file() && is_private(&m) && m.len() <= 256)
    {
        return;
    }
    let mut bytes = Vec::new();
    if marker.take(257).read_to_end(&mut bytes).is_err() {
        return;
    }
    let Ok(owner) = serde_json::from_slice::<Owner>(&bytes) else {
        return;
    };
    if owner.version != 1 || owner.instance.ensure_valid().is_err() {
        return;
    }
    if !fs::symlink_metadata(path).is_ok_and(|current| {
        current.dev() == directory.dev() && current.ino() == directory.ino() && current.is_dir()
    }) {
        return;
    }
    if let Err(error) = fs::remove_dir_all(path) {
        tracing::warn!(target: "gatehouse_server::workspace_artifacts::directory", kind = ?error.kind(), "stale workspace artifact cache cleanup failed");
    }
}
#[cfg(unix)]
fn is_private(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.uid() == nix::unistd::geteuid().as_raw() && metadata.mode().trailing_zeros() >= 6
}

#[cfg(test)]
mod tests;
