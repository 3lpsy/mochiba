use gatehouse_store::StoreError;
use mochiba_private_files::FileRefusal;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum BackupError {
    #[error("the copy interval must be between {min} and {max} seconds")]
    Interval { min: u64, max: u64 },
    #[error("the data directory must be an absolute path")]
    DataDir,
    #[error(transparent)]
    File(#[from] FileRefusal),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the copy task stopped before it finished")]
    Interrupted,
}
