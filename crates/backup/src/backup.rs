use std::{
    ops::RangeInclusive,
    path::{Path, PathBuf},
    time::Duration,
};

use gatehouse_store::Store;

use crate::{BackupError, files};

/// Inside the data directory, so the copy shares its owner, mode and host backup.
pub const BACKUPS_DIR: &str = "backups";
pub const COPY_FILE: &str = "gatehouse.db";
/// One minute to thirty days.
pub const INTERVAL_SECS: RangeInclusive<u64> = 60..=2_592_000;

/// Writes `<data-dir>/backups/gatehouse.db` from a running SQLite store.
pub struct Backup {
    pub(crate) store: Store,
    pub(crate) directory: PathBuf,
    pub(crate) interval: Duration,
}

impl Backup {
    pub fn new(store: Store, data_dir: &Path, interval_secs: u64) -> Result<Self, BackupError> {
        if !INTERVAL_SECS.contains(&interval_secs) {
            return Err(BackupError::Interval {
                min: *INTERVAL_SECS.start(),
                max: *INTERVAL_SECS.end(),
            });
        }
        if !data_dir.is_absolute() {
            return Err(BackupError::DataDir);
        }
        Ok(Self {
            store,
            directory: data_dir.join(BACKUPS_DIR),
            interval: Duration::from_secs(interval_secs),
        })
    }

    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.directory.join(COPY_FILE)
    }

    /// Replace the copy with the database as it is now. Returns the copy's size in bytes.
    pub async fn write(&self) -> Result<u64, BackupError> {
        let directory = self.directory.clone();
        let partial = blocking(move || files::prepare(&directory)).await?;
        let copied = self.store.copy_into(&partial).await;
        let target = self.path();
        blocking(move || match copied {
            Ok(()) => files::publish(&partial, &target),
            Err(error) => {
                files::discard(&partial);
                Err(error.into())
            }
        })
        .await
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, BackupError> + Send + 'static,
) -> Result<T, BackupError> {
    tokio::task::spawn_blocking(gatehouse_trace_context::in_current_context_blocking(work))
        .await
        .map_err(|_| BackupError::Interrupted)?
}
