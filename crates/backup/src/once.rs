use std::path::Path;

use gatehouse_store::Store;

use crate::{BACKUPS_DIR, BackupError, backup::blocking, files};

/// The copy a 0.6.0 start writes before it reseals credentials an earlier version sealed.
pub const PRE_RESEAL_FILE: &str = "gatehouse-pre-0.6.0.db";

/// Writes `<data-dir>/backups/<name>` from a running SQLite store unless a file of that name is
/// already there, which is never replaced. Returns the new copy's size in bytes.
pub async fn write_once(
    store: &Store,
    data_dir: &Path,
    name: &str,
) -> Result<Option<u64>, BackupError> {
    if !data_dir.is_absolute() {
        return Err(BackupError::DataDir);
    }
    let directory = data_dir.join(BACKUPS_DIR);
    let target = directory.join(name);
    if std::fs::symlink_metadata(&target).is_ok() {
        return Ok(None);
    }
    let partial = blocking(move || files::prepare(&directory)).await?;
    let copied = store.copy_into(&partial).await;
    blocking(move || match copied {
        Ok(()) => files::publish_new(&partial, &target).map(Some),
        Err(error) => {
            files::discard(&partial);
            Err(error.into())
        }
    })
    .await
}
