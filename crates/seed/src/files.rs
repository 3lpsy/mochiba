use crate::SeedError;
use std::{io::Read, path::Path};

pub(crate) const MAX_SEED_BYTES: u64 = 1024 * 1024;
/// The vault's own ceiling for a credential value.
pub(crate) const MAX_VALUE_BYTES: u64 = 65_536;

/// Reads a bounded UTF-8 file named by an absolute path.
pub(crate) fn read(path: &Path, limit: u64) -> Result<String, SeedError> {
    let error = || SeedError::File(path.to_owned());
    if !path.is_absolute() {
        return Err(SeedError::Invalid("file paths must be absolute"));
    }
    let mut value = String::new();
    std::fs::File::open(path)
        .map_err(|_| error())?
        .take(limit + 1)
        .read_to_string(&mut value)
        .map_err(|_| error())?;
    if value.is_empty() || value.len() as u64 > limit {
        return Err(error());
    }
    Ok(value)
}

/// A mounted secret usually ends in one newline that is not part of the value.
pub(crate) fn read_value(path: &Path, limit: u64) -> Result<String, SeedError> {
    let mut value = read(path, limit)?;
    value.truncate(value.trim_end_matches(['\r', '\n']).len());
    if value.is_empty() {
        return Err(SeedError::File(path.to_owned()));
    }
    Ok(value)
}
