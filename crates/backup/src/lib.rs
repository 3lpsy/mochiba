//! A consistent, private copy of the SQLite database beside a running server.

mod backup;
mod error;
mod files;
mod once;
mod run;

pub use backup::{BACKUPS_DIR, Backup, COPY_FILE, INTERVAL_SECS};
pub use error::BackupError;
pub use once::{PRE_RESEAL_FILE, write_once};

#[cfg(test)]
mod tests;
