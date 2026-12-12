use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use deployer::DeployError;

/// Normalize a tar entry path into a safe rootfs-relative path.
/// Rejects NUL bytes, leading `/`, `..`, backslashes, and Windows drive prefixes.
pub fn sanitize_relative_path(raw: &Path) -> Result<PathBuf, DeployError> {
    let bytes = raw.as_os_str().as_bytes();
    if bytes.contains(&0) || is_windows_drive_prefix(bytes) {
        return Err(DeployError::Invalid);
    }
    let mut clean = PathBuf::new();
    for component in raw.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let part_bytes = part.as_bytes();
                if part_bytes.is_empty()
                    || part_bytes.contains(&0)
                    || part_bytes.contains(&b'/')
                    || part_bytes.contains(&b'\\')
                {
                    return Err(DeployError::Invalid);
                }
                clean.push(part);
            }
            Component::RootDir | Component::ParentDir | Component::Prefix(_) => {
                return Err(DeployError::Invalid);
            }
        }
    }
    Ok(clean)
}

/// Verify `root` is a non-symlink directory and no existing prefix of `rel` under `root` is a symlink.
pub fn ensure_no_symlink_ancestors(root: &Path, rel: &Path) -> Result<(), DeployError> {
    let root_meta = fs::symlink_metadata(root).map_err(|_| DeployError::Unavailable)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(DeployError::Invalid);
    }
    let mut cursor = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(part) = component else {
            return Err(DeployError::Invalid);
        };
        cursor.push(part);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(DeployError::Invalid),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(_) => return Err(DeployError::Unavailable),
        }
    }
    Ok(())
}

/// Ensure a symlink at `link_rel` pointing to `target` never traverses above the rootfs root (`depth >= 0`).
pub fn ensure_symlink_contained(link_rel: &Path, target: &Path) -> Result<(), DeployError> {
    let target_bytes = target.as_os_str().as_bytes();
    if target_bytes.is_empty() || target_bytes.contains(&0) || is_windows_drive_prefix(target_bytes)
    {
        return Err(DeployError::Invalid);
    }
    let mut depth: usize = if target.is_absolute() {
        0
    } else {
        link_rel.parent().map_or(0, |parent| {
            parent
                .components()
                .filter(|c| matches!(c, Component::Normal(_)))
                .count()
        })
    };
    for (index, component) in target.components().enumerate() {
        match component {
            Component::RootDir if index == 0 => depth = 0,
            Component::RootDir | Component::Prefix(_) => return Err(DeployError::Invalid),
            Component::CurDir => {}
            Component::Normal(part) => {
                if part.as_bytes().contains(&0) {
                    return Err(DeployError::Invalid);
                }
                depth = depth.checked_add(1).ok_or(DeployError::Invalid)?;
            }
            Component::ParentDir => {
                depth = depth.checked_sub(1).ok_or(DeployError::Invalid)?;
            }
        }
    }
    Ok(())
}

fn is_windows_drive_prefix(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}
