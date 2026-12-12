use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use deployer::{Bootstrap, DeployError};
use nix::unistd::geteuid;
use uuid::Uuid;

const AUTH_DIR_PREFIX: &str = ".auth-";

/// Non-secret bootstrap payloads staged into read-only `/seed` (token is delivered over `exec -i` stdin).
pub(crate) struct SeedPayloads {
    pub server_ca: String,
    pub orchestrator_config: String,
}

impl From<&Bootstrap> for SeedPayloads {
    fn from(bootstrap: &Bootstrap) -> Self {
        Self {
            server_ca: bootstrap.server_ca.clone(),
            orchestrator_config: bootstrap.orchestrator_config.clone(),
        }
    }
}

/// Ensures staged seed/auth dirs are cleaned up if `provision` is cancelled or returns early.
pub(crate) struct SeedRollbackGuard {
    state_dir: PathBuf,
    id: Uuid,
    is_active: bool,
}

impl SeedRollbackGuard {
    pub(crate) fn new(state_dir: PathBuf, id: Uuid) -> Self {
        Self {
            state_dir,
            id,
            is_active: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.is_active = false;
    }
}

impl Drop for SeedRollbackGuard {
    fn drop(&mut self) {
        if self.is_active {
            let _ = remove_lease_dirs(&self.state_dir, self.id);
        }
    }
}

pub(crate) fn seed_dir_path(state_dir: &Path, id: Uuid) -> PathBuf {
    state_dir.join(Bootstrap::machine_name(id))
}

pub(crate) fn auth_dir_path(state_dir: &Path, id: Uuid) -> PathBuf {
    state_dir.join(format!("{AUTH_DIR_PREFIX}{}", Bootstrap::machine_name(id)))
}

/// Verify `state_dir` is a real canonical directory owned by the current UID with private mode.
pub(crate) fn ensure_state_dir(state_dir: &Path) -> Result<(), DeployError> {
    let meta = fs::symlink_metadata(state_dir).map_err(|_| DeployError::Unavailable)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(DeployError::Invalid);
    }
    let canonical = fs::canonicalize(state_dir).map_err(|_| DeployError::Unavailable)?;
    if canonical != state_dir
        || meta.uid() != geteuid().as_raw()
        || meta.permissions().mode() & 0o077 != 0
    {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

/// Verify `candidate` sits strictly under `state_dir` with normal segments and no symlink ancestors.
pub(crate) fn ensure_under_state_dir(
    state_dir: &Path,
    candidate: &Path,
) -> Result<(), DeployError> {
    let rel = candidate
        .strip_prefix(state_dir)
        .map_err(|_| DeployError::Invalid)?;
    let mut has_component = false;
    for component in rel.components() {
        match component {
            Component::Normal(_) => has_component = true,
            _ => return Err(DeployError::Invalid),
        }
    }
    if !has_component {
        return Err(DeployError::Invalid);
    }
    deployer_oci::ensure_no_symlink_ancestors(state_dir, rel)
}

/// Write a single private file using `O_NOFOLLOW`, `create_new`, `sync_all`, and FD `fchmod`.
pub(crate) fn write_private_file(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    mode: u32,
) -> Result<(), DeployError> {
    let path = dir.join(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|err| match err.kind() {
            ErrorKind::AlreadyExists => DeployError::Conflict,
            _ => DeployError::Unavailable,
        })?;
    file.write_all(bytes)
        .map_err(|_| DeployError::Unavailable)?;
    file.sync_all().map_err(|_| DeployError::Unavailable)?;
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|_| DeployError::Unavailable)?;
    Ok(())
}

/// Create `<state_dir>/mochiba-<id>` (`0700`) and write `0400` non-secret seed files (`ca.pem`, `worker.toml`).
pub(crate) fn stage_seed_dir(
    state_dir: &Path,
    id: Uuid,
    payloads: &SeedPayloads,
) -> Result<PathBuf, DeployError> {
    ensure_state_dir(state_dir)?;
    let dir = seed_dir_path(state_dir, id);
    ensure_under_state_dir(state_dir, &dir)?;

    DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|err| match err.kind() {
            ErrorKind::AlreadyExists => DeployError::Conflict,
            _ => DeployError::Unavailable,
        })?;

    let write_res = (|| {
        write_private_file(&dir, "ca.pem", payloads.server_ca.as_bytes(), 0o400)?;
        write_private_file(
            &dir,
            "worker.toml",
            payloads.orchestrator_config.as_bytes(),
            0o400,
        )?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = deployer_oci::remove_dir_all_nofollow(&dir);
        return Err(err);
    }
    Ok(dir)
}

/// Remove `.auth-mochiba-<id>` and `mochiba-<id>` independently without following symlinks.
pub(crate) fn remove_lease_dirs(state_dir: &Path, id: Uuid) -> Result<(), DeployError> {
    ensure_state_dir(state_dir)?;
    let auth = auth_dir_path(state_dir, id);
    let seed = seed_dir_path(state_dir, id);
    let auth_res = remove_checked_dir(state_dir, &auth);
    let seed_res = remove_checked_dir(state_dir, &seed);
    auth_res.and(seed_res)
}

fn remove_checked_dir(state_dir: &Path, candidate: &Path) -> Result<(), DeployError> {
    ensure_under_state_dir(state_dir, candidate)?;
    deployer_oci::remove_dir_all_nofollow(candidate)
}

/// Scan `state_dir` for leftover `mochiba-<uuid>` seed dirs and `.auth-mochiba-<uuid>` auth dirs.
pub(crate) fn list_seed_dir_leases(state_dir: &Path) -> Result<BTreeSet<Uuid>, DeployError> {
    ensure_state_dir(state_dir)?;
    let mut ids = BTreeSet::new();
    let entries = fs::read_dir(state_dir).map_err(|_| DeployError::Unavailable)?;
    for entry in entries {
        let entry = entry.map_err(|_| DeployError::Unavailable)?;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(raw) = file_name.to_str() else {
            continue;
        };
        let normalized = raw.strip_prefix(AUTH_DIR_PREFIX).unwrap_or(raw);
        if let Some(id) = Bootstrap::parse_machine_name(normalized) {
            ids.insert(id);
        }
    }
    Ok(ids)
}
