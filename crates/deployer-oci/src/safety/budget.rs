use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use deployer::DeployError;

pub const DEFAULT_MAX_ENTRIES: usize = 250_000;

/// Tracks cumulative unpacked entry count and byte limits during OCI layer extraction.
#[derive(Debug, Clone)]
pub struct ExtractionBudget {
    max_bytes: u64,
    max_entries: usize,
    used_bytes: u64,
    used_entries: usize,
}

impl ExtractionBudget {
    pub const fn new(max_bytes: u64, max_entries: usize) -> Self {
        Self {
            max_bytes,
            max_entries,
            used_bytes: 0,
            used_entries: 0,
        }
    }

    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    pub const fn remaining_bytes(&self) -> u64 {
        self.max_bytes.saturating_sub(self.used_bytes)
    }

    pub fn charge_entry(&mut self) -> Result<(), DeployError> {
        let next = self
            .used_entries
            .checked_add(1)
            .ok_or(DeployError::Invalid)?;
        if next > self.max_entries {
            return Err(DeployError::Invalid);
        }
        self.used_entries = next;
        Ok(())
    }

    pub fn charge_bytes(&mut self, bytes: u64) -> Result<(), DeployError> {
        let next = self
            .used_bytes
            .checked_add(bytes)
            .ok_or(DeployError::Invalid)?;
        if next > self.max_bytes {
            return Err(DeployError::Invalid);
        }
        self.used_bytes = next;
        Ok(())
    }
}

/// Return `true` when `value` is a 64-character ASCII hexadecimal SHA-256 digest.
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Open an existing regular file without following symlinks and verify `fstat` file type.
pub(crate) fn open_regular_nofollow(path: &Path) -> Result<File, DeployError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                DeployError::Invalid
            } else {
                DeployError::Unavailable
            }
        })?;
    let meta = file.metadata().map_err(|_| DeployError::Unavailable)?;
    if !meta.file_type().is_file() {
        return Err(DeployError::Invalid);
    }
    Ok(file)
}
