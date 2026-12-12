use std::fs;
use std::path::Path;

use orch_runtime::RuntimeError;

use crate::config::ensure_clean_absolute;

/// Remove a session artifact directory after verifying clean absolute containment and non-symlink type.
pub fn cleanup_artifact_dir(state_dir: &Path, artifact_dir: &Path) -> Result<(), RuntimeError> {
    ensure_clean_absolute(state_dir, "firecracker.state_dir")?;
    ensure_clean_absolute(artifact_dir, "artifact_dir")?;
    if !artifact_dir.starts_with(state_dir) || artifact_dir == state_dir {
        return Err(RuntimeError::invalid(
            "artifact_dir",
            "refusing to clean path outside Firecracker state_dir",
        ));
    }
    match fs::symlink_metadata(artifact_dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(RuntimeError::invalid(
                "artifact_dir",
                "refusing to remove symlinked artifact directory",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(RuntimeError::io(
                "inspect Firecracker session artifacts",
                error,
            ));
        }
        Ok(_) => {}
    }
    match fs::remove_dir_all(artifact_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RuntimeError::io(
            "remove Firecracker session artifacts",
            error,
        )),
    }
}

pub(crate) fn ensure_vm_id(vm_id: &str) -> Result<(), RuntimeError> {
    let valid = vm_id.starts_with("gatehouse-fc-")
        && vm_id.len() <= 128
        && vm_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !valid {
        return Err(RuntimeError::invalid(
            "vm_id",
            "must start with gatehouse-fc- and contain only ASCII alphanumerics and hyphens",
        ));
    }
    Ok(())
}

pub(crate) fn path_str<'a>(path: &'a Path, field: &'static str) -> Result<&'a str, RuntimeError> {
    path.to_str()
        .ok_or_else(|| RuntimeError::invalid(field, "must be valid UTF-8"))
}
