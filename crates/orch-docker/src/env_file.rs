use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use orch_runtime::{EnvironmentVariables, RuntimeError};

pub(crate) struct EnvironmentFile {
    path: PathBuf,
}

impl EnvironmentFile {
    pub(crate) fn create(
        directory: &Path,
        name: &str,
        environment: &EnvironmentVariables,
    ) -> Result<Option<Self>, RuntimeError> {
        if environment.is_empty() {
            return Ok(None);
        }
        fs::create_dir_all(directory)
            .map_err(|error| RuntimeError::io("create Docker state directory", error))?;
        let metadata = fs::symlink_metadata(directory)
            .map_err(|error| RuntimeError::io("inspect Docker state directory", error))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(RuntimeError::invalid(
                "docker.state_directory",
                "must not be a symlink",
            ));
        }
        set_private_permissions(directory, true)?;
        let path = directory.join(format!("{name}.env"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| RuntimeError::io("create Docker environment file", error))?;
        let environment_file = Self { path: path.clone() };
        set_private_permissions(&path, false)?;
        for (key, value) in environment.iter() {
            if value.expose().contains(['\r', '\n']) {
                return Err(RuntimeError::invalid(
                    "environment",
                    "Docker environment values must not contain newlines",
                ));
            }
            writeln!(file, "{key}={}", value.expose())
                .map_err(|error| RuntimeError::io("write Docker environment file", error))?;
        }
        file.sync_all()
            .map_err(|error| RuntimeError::io("sync Docker environment file", error))?;
        Ok(Some(environment_file))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn remove(self) -> Result<(), RuntimeError> {
        fs::remove_file(&self.path)
            .map_err(|error| RuntimeError::io("remove Docker environment file", error))
    }
}

impl Drop for EnvironmentFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
fn set_private_permissions(path: &Path, is_directory: bool) -> Result<(), RuntimeError> {
    use std::os::unix::fs::PermissionsExt;

    let mode = if is_directory { 0o700 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| RuntimeError::io("set Docker state permissions", error))
}

#[cfg(not(unix))]
fn set_private_permissions(_path: &Path, _is_directory: bool) -> Result<(), RuntimeError> {
    Ok(())
}
