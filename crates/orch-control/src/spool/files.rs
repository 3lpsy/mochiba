use std::fs::{File, OpenOptions};
use std::path::{Component, Path};

use crate::ControlError;

pub(crate) fn ensure_directory(path: &Path) -> Result<(), ControlError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(ControlError::Invalid);
    }
    let mut cursor = std::path::PathBuf::new();
    for part in path.components() {
        cursor.push(part);
        match std::fs::symlink_metadata(&cursor) {
            Ok(metadata) if metadata.is_dir() && !metadata.is_symlink() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0 {
                        return Err(ControlError::Invalid);
                    }
                }
            }
            Ok(_) => return Err(ControlError::Invalid),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder
                    .create(&cursor)
                    .map_err(|_| ControlError::Unavailable)?;
                if let Some(parent) = cursor.parent() {
                    File::open(parent)
                        .and_then(|directory| directory.sync_all())
                        .map_err(|_| ControlError::Unavailable)?;
                }
            }
            Err(_) => return Err(ControlError::Unavailable),
        }
    }
    ensure_private(&std::fs::metadata(path).map_err(|_| ControlError::Unavailable)?)
}

pub(crate) fn open_private(path: &Path, create: bool) -> Result<File, ControlError> {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| ControlError::Unavailable)?;
    let metadata = file.metadata().map_err(|_| ControlError::Unavailable)?;
    if !metadata.is_file() {
        return Err(ControlError::Invalid);
    }
    ensure_private(&metadata)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(ControlError::Invalid);
        }
    }
    Ok(file)
}

fn ensure_private(metadata: &std::fs::Metadata) -> Result<(), ControlError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != nix::unistd::geteuid().as_raw() {
            return Err(ControlError::Invalid);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        return Err(ControlError::Invalid);
    }
    Ok(())
}
