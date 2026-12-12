use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use deployer::DeployError;

use super::paths::ensure_no_symlink_ancestors;

pub(crate) enum WhiteoutAction<'a> {
    None,
    OpaqueDir,
    DeleteEntry(&'a OsStr),
    IgnoreMeta,
}

pub(crate) fn classify_whiteout(name: &OsStr) -> Result<WhiteoutAction<'_>, DeployError> {
    let bytes = name.as_bytes();
    let Some(rest) = bytes.strip_prefix(b".wh.") else {
        return Ok(WhiteoutAction::None);
    };
    if bytes == b".wh..wh..opq" {
        return Ok(WhiteoutAction::OpaqueDir);
    }
    if bytes.starts_with(b".wh..wh.") {
        return Ok(WhiteoutAction::IgnoreMeta);
    }
    if rest.is_empty()
        || rest == b"."
        || rest == b".."
        || rest.contains(&b'/')
        || rest.contains(&b'\\')
        || rest.contains(&0)
    {
        return Err(DeployError::Invalid);
    }
    Ok(WhiteoutAction::DeleteEntry(OsStr::from_bytes(rest)))
}

pub(crate) fn apply_opaque_dir(rootfs: &Path, parent_rel: &Path) -> Result<(), DeployError> {
    ensure_no_symlink_ancestors(rootfs, parent_rel)?;
    let dir = rootfs.join(parent_rel);
    match fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(DeployError::Unavailable),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            return Err(DeployError::Invalid);
        }
        Ok(_) => {}
    }
    for entry in fs::read_dir(&dir).map_err(|_| DeployError::Unavailable)? {
        let entry = entry.map_err(|_| DeployError::Unavailable)?;
        remove_path_nofollow(&entry.path())?;
    }
    Ok(())
}

pub(crate) fn apply_whiteout_entry(
    rootfs: &Path,
    parent_rel: &Path,
    target: &OsStr,
) -> Result<(), DeployError> {
    ensure_no_symlink_ancestors(rootfs, parent_rel)?;
    remove_path_nofollow(&rootfs.join(parent_rel).join(target))
}

/// Remove a file, symlink, or directory tree without ever following a symlink at `path`.
pub(crate) fn remove_path_nofollow(path: &Path) -> Result<(), DeployError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(DeployError::Unavailable),
        Ok(meta) if meta.file_type().is_dir() => {
            restore_dir_write_bits(path);
            fs::remove_dir_all(path).map_err(|_| DeployError::Unavailable)
        }
        Ok(_) => fs::remove_file(path).map_err(|_| DeployError::Unavailable),
    }
}

/// Remove a directory tree without following symlinks, restoring owner write bits first.
pub fn remove_dir_all_nofollow(path: &Path) -> Result<(), DeployError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(DeployError::Unavailable),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(DeployError::Invalid),
        Ok(_) => {
            restore_dir_write_bits(path);
            fs::remove_dir_all(path).map_err(|_| DeployError::Unavailable)
        }
    }
}

/// Recursively restore `0o700` bits on non-symlink directories so cleanup cannot fail with `EACCES`.
pub fn restore_dir_write_bits(root: &Path) {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode();
    if mode & 0o700 != 0o700 {
        let _ = fs::set_permissions(root, fs::Permissions::from_mode(mode | 0o700));
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            restore_dir_write_bits(&entry.path());
        }
    }
}
