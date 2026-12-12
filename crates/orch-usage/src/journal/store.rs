use super::io::{read_state, write_atomic};
use super::types::{
    FullJournalPolicy, JournalState, UsageRecord, compact_state, prepare_append_bytes,
};
use crate::UsageError;
use gatehouse_wire::{ActorId, EnsureValid, SessionId};
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
};

/// Exclusively owned local spool. The parent directory must be private to the orchestrator.
pub struct Journal {
    path: PathBuf,
    state: JournalState,
    max_bytes: usize,
    policy: FullJournalPolicy,
    _lock: File,
}

impl Journal {
    pub fn open(path: &Path, max_bytes: usize) -> Result<Self, UsageError> {
        Self::open_with_policy(path, max_bytes, FullJournalPolicy::Reject)
    }

    pub fn open_with_policy(
        path: &Path,
        max_bytes: usize,
        policy: FullJournalPolicy,
    ) -> Result<Self, UsageError> {
        if !(1024..=64 * 1024 * 1024).contains(&max_bytes) {
            return Err(UsageError::Invalid(
                "journal capacity must be 1 KiB to 64 MiB".into(),
            ));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| UsageError::Invalid("journal requires a parent directory".into()))?;
        if !parent.is_dir() {
            return Err(UsageError::Invalid("journal directory is missing".into()));
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|error| UsageError::Invalid(error.to_string()))?;
        let state = read_state(path, max_bytes)?;
        Ok(Self {
            path: path.to_owned(),
            state,
            max_bytes,
            policy,
            _lock: lock,
        })
    }

    pub fn set_full_policy(&mut self, policy: FullJournalPolicy) {
        self.policy = policy;
    }

    pub fn dropped_records(&self) -> u64 {
        self.state.dropped_records
    }

    pub fn acknowledged_sequence(&self, session: SessionId) -> Option<u64> {
        self.state.acknowledged.get(&session).copied()
    }

    pub fn pending_count(&self) -> usize {
        self.state.records.len()
    }

    /// Call only after authenticating the session owner; retries retain the original sequence.
    pub fn append(&mut self, actor: ActorId, record: UsageRecord) -> Result<bool, UsageError> {
        record.ensure_valid()?;
        if actor != record.owner_id {
            return Err(UsageError::Denied);
        }
        if let Some(existing) = self.state.records.iter().find(|existing| {
            existing.session_id == record.session_id && existing.sequence == record.sequence
        }) {
            return if existing == &record {
                Ok(false)
            } else {
                Err(UsageError::Conflict)
            };
        }
        if self
            .state
            .session_owners
            .get(&record.session_id)
            .is_some_and(|owner| *owner != actor)
        {
            return Err(UsageError::Denied);
        }
        if self
            .state
            .acknowledged
            .get(&record.session_id)
            .is_some_and(|ack| record.sequence <= *ack)
            || self.state.records.iter().any(|existing| {
                existing.session_id == record.session_id
                    && (existing.owner_id != actor || existing.sequence >= record.sequence)
            })
        {
            return Err(UsageError::Conflict);
        }
        let mut candidate = self.state.clone();
        candidate
            .session_owners
            .insert(record.session_id, record.owner_id);
        candidate.records.push(record);
        let bytes = prepare_append_bytes(
            &mut candidate,
            self.state.records.len(),
            self.max_bytes,
            self.policy,
        )?;
        write_atomic(&self.path, &bytes)?;
        self.state = candidate;
        Ok(true)
    }

    /// Record Gatehouse acknowledgement through `through_sequence` for one session.
    pub fn acknowledge(
        &mut self,
        session: SessionId,
        through_sequence: u64,
    ) -> Result<(), UsageError> {
        session
            .ensure_valid()
            .map_err(|error| UsageError::Invalid(error.to_string()))?;
        if let Some(&current) = self.state.acknowledged.get(&session) {
            if through_sequence < current {
                return Err(UsageError::Invalid(
                    "acknowledgement cursor cannot move backwards".into(),
                ));
            }
            if through_sequence == current {
                return Ok(());
            }
        }
        let mut candidate = self.state.clone();
        candidate.acknowledged.insert(session, through_sequence);
        let bytes = serde_json::to_vec(&candidate)?;
        write_atomic(&self.path, &bytes)?;
        self.state = candidate;
        Ok(())
    }

    /// Remove acknowledged records and atomically rewrite the journal under its exclusive lock.
    pub fn compact_acknowledged(&mut self) -> Result<usize, UsageError> {
        let mut candidate = self.state.clone();
        let removed = compact_state(&mut candidate);
        if removed == 0 {
            return Ok(0);
        }
        let bytes = serde_json::to_vec(&candidate)?;
        write_atomic(&self.path, &bytes)?;
        self.state = candidate;
        Ok(removed)
    }

    /// Advance acknowledgement cursors and compact all acknowledged records in one atomic write.
    pub fn acknowledge_and_compact(
        &mut self,
        acknowledged: &[(SessionId, u64)],
    ) -> Result<usize, UsageError> {
        let mut candidate = self.state.clone();
        let mut changed = false;
        for &(session, sequence) in acknowledged {
            session
                .ensure_valid()
                .map_err(|error| UsageError::Invalid(error.to_string()))?;
            let current = candidate.acknowledged.get(&session).copied().unwrap_or(0);
            if sequence < current {
                return Err(UsageError::Invalid(
                    "acknowledgement cursor cannot move backwards".into(),
                ));
            }
            if sequence > current || !candidate.acknowledged.contains_key(&session) {
                candidate.acknowledged.insert(session, sequence);
                changed = true;
            }
        }
        let removed = compact_state(&mut candidate);
        if changed || removed > 0 {
            let bytes = serde_json::to_vec(&candidate)?;
            write_atomic(&self.path, &bytes)?;
            self.state = candidate;
        }
        Ok(removed)
    }

    pub fn is_session_recorded(&self, session: SessionId) -> bool {
        self.state
            .records
            .iter()
            .any(|record| record.session_id == session)
    }

    pub fn records(
        &self,
        actor: ActorId,
        session: SessionId,
    ) -> Result<Vec<UsageRecord>, UsageError> {
        if self
            .state
            .session_owners
            .get(&session)
            .is_some_and(|owner| *owner != actor)
        {
            return Err(UsageError::Denied);
        }
        let records: Vec<_> = self
            .state
            .records
            .iter()
            .filter(|record| record.session_id == session)
            .collect();
        if records.iter().any(|record| record.owner_id != actor) {
            return Err(UsageError::Denied);
        }
        Ok(records.into_iter().cloned().collect())
    }
}
