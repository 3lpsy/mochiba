use mochiba_private_files::{FileCheck, FileKind, FileRefusal, ensure_private};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Component, Path};
use zeroize::Zeroizing;

use crate::IdentityError;

pub(super) fn lock_directory(path: &Path) -> Result<File, IdentityError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(FileRefusal::new(path, FileCheck::NotAbsolute).into());
    }
    let mut cursor = std::path::PathBuf::new();
    for part in path.components() {
        cursor.push(part);
        match std::fs::symlink_metadata(&cursor) {
            Ok(metadata) if metadata.is_dir() && !metadata.is_symlink() => {
                ensure_unwritable_by_others(&cursor, &metadata)?;
            }
            Ok(_) => return Err(FileRefusal::new(&cursor, FileCheck::NotDirectory).into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder
                    .create(&cursor)
                    .map_err(|error| FileRefusal::io(&cursor, "create", &error))?;
                if let Some(parent) = cursor.parent() {
                    sync_directory(parent)?;
                }
            }
            Err(error) => return Err(FileRefusal::io(&cursor, "inspect", &error).into()),
        }
    }
    let metadata =
        std::fs::metadata(path).map_err(|error| FileRefusal::io(path, "inspect", &error))?;
    ensure_private(path, &metadata, FileKind::Directory)?;
    let lock_path = path.join("authority.lock");
    let lock = open_file(&lock_path, true)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => FileRefusal::new(&lock_path, FileCheck::LockHeld),
        TryLockError::Error(error) => FileRefusal::io(&lock_path, "lock", &error),
    })?;
    Ok(lock)
}

pub(super) fn load_bundle(path: &Path) -> Result<Option<Zeroizing<String>>, IdentityError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(FileRefusal::io(path, "inspect", &error).into()),
        Ok(_) => {}
    }
    let file = open_file(path, false)?;
    let mut value = Zeroizing::new(String::new());
    file.take(65_537)
        .read_to_string(&mut value)
        .map_err(|error| FileRefusal::io(path, "read", &error))?;
    if value.is_empty() || value.len() > 65_536 {
        return Err(FileRefusal::new(path, FileCheck::Size(value.len() as u64)).into());
    }
    Ok(Some(value))
}

pub(super) fn store_bundle(path: &Path, bundle: &str) -> Result<(), IdentityError> {
    let parent = path.parent().ok_or(IdentityError::Invalid)?;
    let failed = |operation, error: &std::io::Error| FileRefusal::io(path, operation, error);
    let mut file =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| failed("create", &error))?;
    file.write_all(bundle.as_bytes())
        .map_err(|error| failed("write", &error))?;
    file.as_file()
        .sync_all()
        .map_err(|error| failed("sync", &error))?;
    file.persist_noclobber(path)
        .map_err(|error| failed("persist", &error.error))?;
    sync_directory(parent)
}

fn sync_directory(path: &Path) -> Result<(), IdentityError> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| FileRefusal::io(path, "sync", &error).into())
}

fn open_file(path: &Path, create: bool) -> Result<File, IdentityError> {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|error| FileRefusal::io(path, "open", &error))?;
    let metadata = file
        .metadata()
        .map_err(|error| FileRefusal::io(path, "inspect", &error))?;
    ensure_private(path, &metadata, FileKind::File)?;
    Ok(file)
}

/// An ancestor others can write lets them swap the store, unless it is sticky.
fn ensure_unwritable_by_others(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(), FileRefusal> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = metadata.mode() & 0o7777;
        if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            return Err(FileRefusal::new(
                path,
                FileCheck::Mode {
                    mode,
                    offending: mode & 0o022,
                },
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = (path, metadata);
    Ok(())
}
