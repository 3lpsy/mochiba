use crate::UsageError;
use gatehouse_wire::{ActorId, EnsureValid, SessionId, TurnId, UsageObservation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub turn_id: TurnId,
    pub sequence: u64,
    pub observation: UsageObservation,
}

impl UsageRecord {
    pub(super) fn ensure_valid(&self) -> Result<(), UsageError> {
        self.session_id
            .ensure_valid()
            .and(self.owner_id.ensure_valid())
            .and(self.turn_id.ensure_valid())
            .and(self.observation.ensure_valid())
            .map_err(|error| UsageError::Invalid(error.to_string()))
    }
}

/// Action taken when unacknowledged observations hit the configured journal byte cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullJournalPolicy {
    /// Compact acknowledged records first; if still full, reject with `UsageError::Full`.
    #[default]
    Reject,
    /// Compact acknowledged records first; if still full, drop oldest unacknowledged records
    /// and track the loss in `dropped_records`.
    DropOldest,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct JournalState {
    pub(super) records: Vec<UsageRecord>,
    #[serde(default)]
    pub(super) acknowledged: BTreeMap<SessionId, u64>,
    #[serde(default)]
    pub(super) session_owners: BTreeMap<SessionId, ActorId>,
    #[serde(default)]
    pub(super) dropped_records: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum PersistedJournal {
    Structured(JournalState),
    Legacy(Vec<UsageRecord>),
}

pub(super) fn compact_state(state: &mut JournalState) -> usize {
    let before = state.records.len();
    state.records.retain(|record| {
        state
            .acknowledged
            .get(&record.session_id)
            .is_none_or(|through| record.sequence > *through)
    });
    before - state.records.len()
}

pub(super) fn prepare_append_bytes(
    candidate: &mut JournalState,
    existing_records: usize,
    max_bytes: usize,
    policy: FullJournalPolicy,
) -> Result<Vec<u8>, UsageError> {
    let mut bytes = serde_json::to_vec(candidate)?;
    if bytes.len() <= max_bytes {
        return Ok(bytes);
    }
    if compact_state(candidate) > 0 {
        bytes = serde_json::to_vec(candidate)?;
        if bytes.len() <= max_bytes {
            return Ok(bytes);
        }
    }
    match policy {
        FullJournalPolicy::Reject => {
            tracing::warn!(
                pending_records = existing_records,
                max_bytes,
                "usage journal full; rejecting observation under reject policy"
            );
            Err(UsageError::Full)
        }
        FullJournalPolicy::DropOldest => {
            let mut dropped = 0u64;
            while candidate.records.len() > 1 && bytes.len() > max_bytes {
                candidate.records.remove(0);
                dropped += 1;
                bytes = serde_json::to_vec(candidate)?;
            }
            if bytes.len() > max_bytes {
                return Err(UsageError::Full);
            }
            candidate.dropped_records = candidate.dropped_records.saturating_add(dropped);
            bytes = serde_json::to_vec(candidate)?;
            if bytes.len() > max_bytes {
                return Err(UsageError::Full);
            }
            tracing::warn!(
                dropped_now = dropped,
                total_dropped = candidate.dropped_records,
                max_bytes,
                "usage journal full; evicted oldest unacknowledged observations"
            );
            Ok(bytes)
        }
    }
}
