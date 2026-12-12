use std::path::Path;

use crate::AssetError;

/// Set ownership only on a freshly created private session home, before launching any child.
/// The caller must prevent home reuse and hold the parent directory against other writers.
pub fn ensure_home_identity(home: &Path, uid: u32, gid: u32) -> Result<(), AssetError> {
    #[cfg(unix)]
    {
        ensure_tree_identity(home, uid, gid, 0)
    }
    #[cfg(not(unix))]
    {
        let _ = (uid, gid);
        Err(AssetError::UnsafePath(home.to_path_buf()))
    }
}

#[cfg(unix)]
fn ensure_tree_identity(path: &Path, uid: u32, gid: u32, depth: usize) -> Result<(), AssetError> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        AssetError::io("inspect session home identity", path.to_path_buf(), error)
    })?;
    if depth > 64 || !(metadata.is_dir() || metadata.is_file() && metadata.nlink() == 1) {
        return Err(AssetError::UnsafePath(path.to_path_buf()));
    }
    if metadata.is_dir() {
        for entry in std::fs::read_dir(path).map_err(|error| {
            AssetError::io("inspect session home directory", path.to_path_buf(), error)
        })? {
            let entry = entry.map_err(|error| {
                AssetError::io("inspect session home entry", path.to_path_buf(), error)
            })?;
            ensure_tree_identity(&entry.path(), uid, gid, depth + 1)?;
        }
    }
    // Keep the root private to the daemon until all children have their final ownership.
    if metadata.uid() != uid || metadata.gid() != gid {
        std::os::unix::fs::chown(path, Some(uid), Some(gid)).map_err(|error| {
            AssetError::io("set session home identity", path.to_path_buf(), error)
        })?;
    }
    Ok(())
}
