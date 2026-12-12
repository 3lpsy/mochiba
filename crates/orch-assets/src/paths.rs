use std::fs;
use std::path::Path;

use crate::AssetError;

pub(crate) fn ensure_root(root: &Path, is_private: bool) -> Result<(), AssetError> {
    if !root.is_absolute() {
        return Err(AssetError::UnsafePath(root.to_path_buf()));
    }
    fs::create_dir_all(root)
        .map_err(|error| AssetError::io("create asset root", root.to_path_buf(), error))?;
    ensure_not_symlink(root)?;
    if is_private {
        set_private_directory_permissions(root)?;
    }
    Ok(())
}

fn ensure_not_symlink(path: &Path) -> Result<(), AssetError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| AssetError::io("inspect asset path", path.to_path_buf(), error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(AssetError::UnsafePath(path.to_path_buf()));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn set_private_directory_permissions(path: &Path) -> Result<(), AssetError> {
    orch_filesystem::AssetRoot::new(path)
        .and_then(|root| root.ensure_private())
        .map_err(|_| AssetError::UnsafePath(path.to_path_buf()))
}

#[cfg(not(target_os = "linux"))]
fn set_private_directory_permissions(_path: &Path) -> Result<(), AssetError> {
    Ok(())
}
