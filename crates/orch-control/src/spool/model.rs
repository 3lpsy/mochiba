use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use gatehouse_wire::{EnsureValid, ProfileId};
use serde::{Deserialize, Serialize};

use super::files::{ensure_directory, open_private};
use crate::ControlError;
use crate::reconcile::ReplayState;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpoolIdentity {
    pub orchestrator_id: String,
    pub profile_id: ProfileId,
    pub endpoint: String,
}

impl SpoolIdentity {
    fn ensure_valid(&self) -> Result<(), ControlError> {
        self.profile_id
            .ensure_valid()
            .map_err(|_| ControlError::Invalid)?;
        let endpoint = url::Url::parse(&self.endpoint).map_err(|_| ControlError::Invalid)?;
        if self.orchestrator_id.is_empty()
            || self.orchestrator_id.len() > 128
            || !self
                .orchestrator_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
            || endpoint.scheme() != "https"
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.path() != "/"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    identity: SpoolIdentity,
    state: ReplayState,
}

pub(crate) struct Spool {
    directory: PathBuf,
    identity: SpoolIdentity,
    max_events: usize,
    max_bytes: usize,
    _lock: File,
}

impl Spool {
    pub(crate) fn ensure_profile(&self, profile: ProfileId) -> Result<(), ControlError> {
        if self.identity.profile_id != profile {
            return Err(ControlError::Unauthorized);
        }
        Ok(())
    }

    pub(crate) fn open(
        directory: &Path,
        identity: SpoolIdentity,
        max_events: usize,
        max_bytes: usize,
    ) -> Result<Self, ControlError> {
        identity.ensure_valid()?;
        ensure_directory(directory)?;
        let lock = open_private(&directory.join("controller.lock"), true)?;
        lock.try_lock().map_err(|_| ControlError::Unavailable)?;
        Ok(Self {
            directory: directory.to_owned(),
            identity,
            max_events,
            max_bytes,
            _lock: lock,
        })
    }

    pub(crate) fn load(&self) -> Result<ReplayState, ControlError> {
        let path = self.directory.join("replay.json");
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ReplayState::default());
            }
            Err(_) => return Err(ControlError::Unavailable),
            Ok(_) => {}
        }
        let file = open_private(&path, false)?;
        let limit = self.snapshot_limit()?;
        let mut bytes = Vec::new();
        file.take(u64::try_from(limit).map_err(|_| ControlError::Invalid)? + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ControlError::Unavailable)?;
        if bytes.len() > limit {
            return Err(ControlError::Backpressure);
        }
        let snapshot: Snapshot =
            serde_json::from_slice(&bytes).map_err(|_| ControlError::Invalid)?;
        if snapshot.version != 1 || snapshot.identity != self.identity {
            return Err(ControlError::Unauthorized);
        }
        snapshot
            .state
            .ensure_valid(self.max_events, self.max_bytes)?;
        Ok(snapshot.state)
    }

    pub(crate) fn save(&self, state: &ReplayState) -> Result<(), ControlError> {
        state.ensure_valid(self.max_events, self.max_bytes)?;
        let snapshot = Snapshot {
            version: 1,
            identity: self.identity.clone(),
            state: state.clone(),
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| ControlError::Invalid)?;
        if bytes.len() > self.snapshot_limit()? {
            return Err(ControlError::Backpressure);
        }
        let mut temporary = tempfile::NamedTempFile::new_in(&self.directory)
            .map_err(|_| ControlError::Unavailable)?;
        temporary
            .write_all(&bytes)
            .map_err(|_| ControlError::Unavailable)?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|_| ControlError::Unavailable)?;
        temporary
            .persist(self.directory.join("replay.json"))
            .map_err(|_| ControlError::Unavailable)?;
        File::open(&self.directory)
            .and_then(|file| file.sync_all())
            .map_err(|_| ControlError::Unavailable)?;
        Ok(())
    }

    fn snapshot_limit(&self) -> Result<usize, ControlError> {
        self.max_events
            .checked_mul(64)
            .and_then(|overhead| {
                overhead.checked_add(65_536 + crate::filesystem::MAX_FILESYSTEM_RECEIPT_BYTES)
            })
            .and_then(|overhead| self.max_bytes.checked_add(overhead))
            .ok_or(ControlError::Invalid)
    }
}
