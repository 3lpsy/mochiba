use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::Ipv4Addr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use deployer::{Bootstrap, DeployError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::paths::leases_dir;

const MAX_LEASE_JSON_BYTES: u64 = 64 * 1024;

/// Private lease metadata stored outside any jailer chroot at `<state_dir>/leases/mochiba-<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LeaseMetadata {
    pub(crate) compute_id: Uuid,
    pub(crate) tap_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) guest_ip: Option<Ipv4Addr>,
    pub(crate) artifact_dir: PathBuf,
    pub(crate) api_socket: PathBuf,
    pub(crate) jailed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) start_time_ticks: Option<u64>,
}

pub(crate) fn lease_file_path(state_dir: &Path, id: Uuid) -> PathBuf {
    leases_dir(state_dir).join(format!("{}.json", Bootstrap::machine_name(id)))
}

pub(crate) fn write_lease_create_new(path: &Path, meta: &LeaseMetadata) -> Result<(), DeployError> {
    let bytes = serde_json::to_vec(meta).map_err(|_| DeployError::Unavailable)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                DeployError::Conflict
            } else {
                DeployError::Unavailable
            }
        })?;
    file.write_all(&bytes)
        .map_err(|_| DeployError::Unavailable)?;
    file.sync_all().map_err(|_| DeployError::Unavailable)
}

pub(crate) fn update_lease_atomic(path: &Path, meta: &LeaseMetadata) -> Result<(), DeployError> {
    let bytes = serde_json::to_vec(meta).map_err(|_| DeployError::Unavailable)?;
    let tmp = path.with_extension("json.tmp");
    let _ = fs::remove_file(&tmp);
    let result = (|| -> Result<(), DeployError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|_| DeployError::Unavailable)?;
        file.write_all(&bytes)
            .map_err(|_| DeployError::Unavailable)?;
        file.sync_all().map_err(|_| DeployError::Unavailable)?;
        drop(file);
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .map_err(|_| DeployError::Unavailable)?;
        fs::rename(&tmp, path).map_err(|_| DeployError::Unavailable)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub(crate) fn read_lease(path: &Path) -> Result<Option<LeaseMetadata>, DeployError> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) if error.raw_os_error() == Some(nix::libc::ELOOP) => {
            return Err(DeployError::Invalid);
        }
        Err(_) => return Err(DeployError::Unavailable),
    };
    let meta = file.metadata().map_err(|_| DeployError::Unavailable)?;
    if !meta.file_type().is_file() || meta.len() > MAX_LEASE_JSON_BYTES {
        return Err(DeployError::Invalid);
    }
    let mut buf = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_LEASE_JSON_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| DeployError::Unavailable)?;
    if buf.len() as u64 > MAX_LEASE_JSON_BYTES {
        return Err(DeployError::Invalid);
    }
    let lease = serde_json::from_slice(&buf).map_err(|_| DeployError::Invalid)?;
    Ok(Some(lease))
}

/// Verify `candidate` is strictly inside `state_dir` without `..` or any symlink ancestor.
pub(crate) fn ensure_under_state_dir(
    state_dir: &Path,
    candidate: &Path,
) -> Result<(), DeployError> {
    let rel = candidate
        .strip_prefix(state_dir)
        .map_err(|_| DeployError::Invalid)?;
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(DeployError::Invalid);
    }
    let mut cursor = state_dir.to_path_buf();
    for component in rel.components() {
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(_) => return Err(DeployError::Unavailable),
            Ok(meta) if meta.file_type().is_symlink() => return Err(DeployError::Invalid),
            Ok(_) => {}
        }
    }
    Ok(())
}

pub(crate) fn remove_dir_under_state_dir(
    state_dir: &Path,
    candidate: &Path,
) -> Result<(), DeployError> {
    ensure_under_state_dir(state_dir, candidate)?;
    deployer_oci::remove_dir_all_nofollow(candidate)
}
