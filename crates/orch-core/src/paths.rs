use std::fs;
use std::path::{Path, PathBuf};

use gatehouse_wire::SessionId;

use crate::CoreError;

#[derive(Debug, Clone)]
pub(crate) struct SessionPaths {
    root: PathBuf,
}

impl SessionPaths {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Result<Self, CoreError> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(CoreError::Unauthorized(
                "session home root must be absolute",
            ));
        }
        fs::create_dir_all(&root)
            .map_err(|error| CoreError::io("create session home root", error))?;
        ensure_directory(&root)?;
        set_directory_permissions(&root, 0o711)?;
        let control = root.join(".control");
        fs::create_dir_all(&control)
            .map_err(|error| CoreError::io("create control directory", error))?;
        ensure_directory(&control)?;
        set_directory_permissions(&control, 0o700)?;
        let root = fs::canonicalize(root)
            .map_err(|error| CoreError::io("canonicalize session home root", error))?;
        Ok(Self { root })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn usage_path(&self) -> PathBuf {
        self.root.join(".control/usage.json")
    }

    pub(crate) fn supervision_path(&self) -> PathBuf {
        self.root.join(".control/supervision.json")
    }

    pub(crate) fn home(&self, session_id: SessionId) -> PathBuf {
        self.root.join(session_id.to_string())
    }

    pub(crate) fn cleanup_home(&self, home: &Path) -> Result<(), CoreError> {
        let Some(parent) = home.parent() else {
            return Err(CoreError::Unauthorized("session home path has no parent"));
        };
        if parent != self.root || !home.starts_with(&self.root) {
            return Err(CoreError::Unauthorized("session home escaped its root"));
        }
        match fs::symlink_metadata(home) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(home)
                .map_err(|error| CoreError::io("remove session home", error))?,
            Ok(_) => {
                return Err(CoreError::Unauthorized(
                    "session home is not a regular directory",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(CoreError::io("inspect session home", error)),
        }
        Ok(())
    }
}

#[cfg(unix)]
fn set_directory_permissions(path: &Path, mode: u32) -> Result<(), CoreError> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| CoreError::io("set session home root permissions", error))
}

#[cfg(not(unix))]
fn set_directory_permissions(_path: &Path, _mode: u32) -> Result<(), CoreError> {
    Ok(())
}

fn ensure_directory(path: &Path) -> Result<(), CoreError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| CoreError::io("inspect session directory", error))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(CoreError::Unauthorized(
            "session storage is not a regular directory",
        ));
    }
    Ok(())
}
