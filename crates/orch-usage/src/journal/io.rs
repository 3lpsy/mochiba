use super::types::{JournalState, PersistedJournal};
use crate::UsageError;
use gatehouse_wire::EnsureValid;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

pub(super) fn read_state(path: &Path, max_bytes: usize) -> Result<JournalState, UsageError> {
    match File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
            if bytes.len() > max_bytes {
                return Err(UsageError::Full);
            }
            let state = match serde_json::from_slice::<PersistedJournal>(&bytes)? {
                PersistedJournal::Structured(state) => state,
                PersistedJournal::Legacy(records) => JournalState {
                    records,
                    ..JournalState::default()
                },
            };
            for record in &state.records {
                record.ensure_valid()?;
            }
            for session_id in state.acknowledged.keys() {
                session_id
                    .ensure_valid()
                    .map_err(|error| UsageError::Invalid(error.to_string()))?;
            }
            for (session_id, owner_id) in &state.session_owners {
                session_id
                    .ensure_valid()
                    .and(owner_id.ensure_valid())
                    .map_err(|error| UsageError::Invalid(error.to_string()))?;
            }
            Ok(state)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(JournalState::default()),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), UsageError> {
    let parent = path.parent().expect("validated parent");
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(path)
        .map_err(|error| UsageError::Io(error.error))?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
