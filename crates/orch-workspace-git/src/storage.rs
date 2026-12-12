use crate::GitError;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn trusted_parent(path: &Path) -> Result<(PathBuf, fs::File), GitError> {
    if !path.is_absolute() {
        return Err(GitError::Invalid("absolute managed placement parent"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_DIRECTORY);
    }
    let directory = options.open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() {
        return Err(GitError::Invalid("managed placement parent"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != nix::unistd::geteuid().as_raw()
            || metadata.permissions().mode() & 0o022 != 0
        {
            return Err(GitError::Invalid(
                "placement parent must be executor-owned and not writable by other users",
            ));
        }
    }
    let canonical = path.canonicalize()?;
    ensure_ancestors(&canonical)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let current = fs::metadata(&canonical)?;
        if current.dev() != metadata.dev() || current.ino() != metadata.ino() {
            return Err(GitError::DestinationConflict);
        }
    }
    Ok((canonical, directory))
}
fn ensure_ancestors(path: &Path) -> Result<(), GitError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        for parent in path.ancestors().skip(1) {
            let metadata = fs::metadata(parent)?;
            let mode = metadata.permissions().mode();
            let trusted_owner =
                metadata.uid() == 0 || metadata.uid() == nix::unistd::geteuid().as_raw();
            if !trusted_owner || (mode & 0o022 != 0 && mode & 0o1000 == 0) {
                return Err(GitError::Invalid(
                    "placement ancestors must be trusted directories",
                ));
            }
        }
    }
    Ok(())
}
