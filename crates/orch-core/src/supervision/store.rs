use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::model::{RetentionPolicy, SupervisionSnapshot, SupervisionStorage};
use crate::CoreError;

const MAX_LEDGER_BYTES: usize = 16 * 1024 * 1024;

struct FileBackend {
    path: PathBuf,
    _lock: File,
}

pub(crate) struct SupervisionLedger {
    file: Option<FileBackend>,
    retention: RetentionPolicy,
}

impl SupervisionLedger {
    pub(crate) fn open(
        storage: &SupervisionStorage,
        default_path: &Path,
        retention: RetentionPolicy,
    ) -> Result<(Self, SupervisionSnapshot), CoreError> {
        retention.ensure_valid()?;
        let path = match storage {
            SupervisionStorage::InMemory => {
                return Ok((
                    Self {
                        file: None,
                        retention,
                    },
                    SupervisionSnapshot::default(),
                ));
            }
            SupervisionStorage::Default => default_path.to_path_buf(),
            SupervisionStorage::File(path) => path.clone(),
        };
        let parent = ensure_storage_path(&path)?;
        let lock = open_exclusive_lock(&lock_path(&path))?;
        let snapshot = load_snapshot(&path)?;
        let _ = parent;
        Ok((
            Self {
                file: Some(FileBackend { path, _lock: lock }),
                retention,
            },
            snapshot,
        ))
    }

    pub(crate) fn save(
        &self,
        snapshot: &mut SupervisionSnapshot,
        now_unix_seconds: u64,
    ) -> Result<(), CoreError> {
        snapshot.prune(&self.retention, now_unix_seconds);
        snapshot.ensure_valid()?;
        let Some(file) = &self.file else {
            return Ok(());
        };
        let bytes = serde_json::to_vec(snapshot)
            .map_err(|_| CoreError::Supervision("could not encode supervision ledger"))?;
        if bytes.len() > MAX_LEDGER_BYTES {
            return Err(CoreError::Supervision(
                "supervision ledger exceeds maximum size",
            ));
        }
        let parent = file
            .path
            .parent()
            .ok_or(CoreError::Supervision("ledger path has no parent"))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| CoreError::io("create temporary supervision ledger", error))?;
        set_private_file_permissions(temporary.path())?;
        temporary
            .write_all(&bytes)
            .map_err(|error| CoreError::io("write supervision ledger", error))?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| CoreError::io("sync supervision ledger", error))?;
        temporary
            .persist(&file.path)
            .map_err(|error| CoreError::io("persist supervision ledger", error.error))?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| CoreError::io("sync supervision ledger directory", error))?;
        Ok(())
    }
}

pub(crate) fn unix_timestamp_seconds() -> Result<u64, CoreError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CoreError::InvalidClock)
        .map(|duration| duration.as_secs())
}

fn ensure_storage_path(path: &Path) -> Result<PathBuf, CoreError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(CoreError::Unauthorized(
            "supervision ledger path must be absolute and normalized",
        ));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(CoreError::Unauthorized(
            "supervision ledger path requires a parent directory",
        ))?;
    fs::create_dir_all(parent)
        .map_err(|error| CoreError::io("create supervision ledger directory", error))?;
    let metadata = fs::symlink_metadata(parent)
        .map_err(|error| CoreError::io("inspect supervision ledger directory", error))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(CoreError::Unauthorized(
            "supervision ledger directory is not a regular directory",
        ));
    }
    set_private_directory_permissions(parent)?;
    Ok(parent.to_path_buf())
}

fn lock_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_owned();
    os.push(".lock");
    PathBuf::from(os)
}

fn open_exclusive_lock(path: &Path) -> Result<File, CoreError> {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(CoreError::Unauthorized(
            "supervision ledger lock is not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options
        .open(path)
        .map_err(|error| CoreError::io("open supervision ledger lock", error))?;
    lock.try_lock()
        .map_err(|_| CoreError::Conflict("supervision ledger is already locked"))?;
    Ok(lock)
}

fn load_snapshot(path: &Path) -> Result<SupervisionSnapshot, CoreError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SupervisionSnapshot::default());
        }
        Err(error) => return Err(CoreError::io("inspect supervision ledger", error)),
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(CoreError::Unauthorized(
                    "supervision ledger is not a regular file",
                ));
            }
        }
    }
    let file = File::open(path).map_err(|error| CoreError::io("open supervision ledger", error))?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(MAX_LEDGER_BYTES).unwrap_or(u64::MAX) + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CoreError::io("read supervision ledger", error))?;
    if bytes.len() > MAX_LEDGER_BYTES {
        return Err(CoreError::Supervision(
            "supervision ledger exceeds maximum size",
        ));
    }
    let snapshot: SupervisionSnapshot = serde_json::from_slice(&bytes)
        .map_err(|_| CoreError::Supervision("supervision ledger JSON is invalid"))?;
    snapshot.ensure_valid()?;
    Ok(snapshot)
}

#[cfg(unix)]
fn set_private_directory_permissions(path: &Path) -> Result<(), CoreError> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|error| CoreError::io("protect supervision ledger directory", error))
}

#[cfg(not(unix))]
fn set_private_directory_permissions(_path: &Path) -> Result<(), CoreError> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> Result<(), CoreError> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|error| CoreError::io("protect supervision ledger", error))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> Result<(), CoreError> {
    Ok(())
}
