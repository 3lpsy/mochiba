use crate::DatabaseFailure;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StoreError {
    #[error("invalid store request: {0}")]
    Invalid(&'static str),
    #[error("document revision conflicts with stored state")]
    Conflict,
    #[error("database operation failed")]
    Database,
    #[error("database connect failed: {0}")]
    Connect(DatabaseFailure),
    #[error("database migration failed: {0}")]
    Migration(DatabaseFailure),
    #[error("database copy failed: {0}")]
    Copy(DatabaseFailure),
}
