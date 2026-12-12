use std::collections::BTreeMap;
use std::path::PathBuf;

use gatehouse_wire::{CommandId, EnsureValid, HarnessKind, SessionId};
use orch_runtime::{
    BackendKind, PersistedRuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};
use serde::{Deserialize, Serialize};

use crate::CoreError;

pub(crate) const LEDGER_VERSION: u32 = 1;
pub(crate) const MAX_RETENTION_ENTRIES: usize = 100_000;
const DEFAULT_MAX_START_RECEIPTS: usize = 4_096;
const DEFAULT_MAX_RETIRED_SESSIONS: usize = 4_096;
const DEFAULT_START_RECEIPT_TTL_SECONDS: u64 = 7 * 24 * 60 * 60;
const DEFAULT_RETIRED_SESSION_TTL_SECONDS: u64 = 30 * 24 * 60 * 60;

/// Storage target for durable session supervision state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SupervisionStorage {
    /// Persist under `<session_home_root>/.control/supervision.json`.
    #[default]
    Default,
    /// Persist at an explicit absolute file path.
    File(PathBuf),
    /// Keep state in memory only; intended for ephemeral unit tests.
    InMemory,
}

/// Bounded retention settings for start receipts and retired session tombstones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub max_start_receipts: usize,
    pub max_retired_sessions: usize,
    pub start_receipt_ttl_seconds: u64,
    pub retired_session_ttl_seconds: u64,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            max_start_receipts: DEFAULT_MAX_START_RECEIPTS,
            max_retired_sessions: DEFAULT_MAX_RETIRED_SESSIONS,
            start_receipt_ttl_seconds: DEFAULT_START_RECEIPT_TTL_SECONDS,
            retired_session_ttl_seconds: DEFAULT_RETIRED_SESSION_TTL_SECONDS,
        }
    }
}

impl RetentionPolicy {
    pub fn ensure_valid(&self) -> Result<(), CoreError> {
        if self.max_start_receipts == 0
            || self.max_start_receipts > MAX_RETENTION_ENTRIES
            || self.max_retired_sessions == 0
            || self.max_retired_sessions > MAX_RETENTION_ENTRIES
            || self.start_receipt_ttl_seconds == 0
            || self.retired_session_ttl_seconds == 0
        {
            return Err(CoreError::Supervision(
                "retention policy limits must be positive and bounded",
            ));
        }
        Ok(())
    }
}

/// Configuration for `SessionManager` durable runtime supervision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupervisionConfig {
    pub storage: SupervisionStorage,
    pub retention: RetentionPolicy,
}

impl SupervisionConfig {
    pub fn in_memory() -> Self {
        Self {
            storage: SupervisionStorage::InMemory,
            retention: RetentionPolicy::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveSessionPhase {
    Starting,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedRuntimeRecord {
    pub process_id: String,
    pub identity: PersistedRuntimeIdentity,
    pub launched_at_unix_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedActiveSession {
    pub session_id: SessionId,
    pub harness: HarnessKind,
    pub backend: BackendKind,
    pub phase: ActiveSessionPhase,
    pub started_at_unix_seconds: u64,
    pub runtimes: Vec<PersistedRuntimeRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedStartReceipt {
    pub session_id: SessionId,
    pub fingerprint: [u8; 32],
    pub recorded_at_unix_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SupervisionSnapshot {
    pub(crate) version: u32,
    pub(crate) active_sessions: BTreeMap<SessionId, PersistedActiveSession>,
    pub(crate) start_receipts: BTreeMap<CommandId, PersistedStartReceipt>,
    pub(crate) start_receipt_floor: Option<CommandId>,
    pub(crate) retired_sessions: BTreeMap<SessionId, u64>,
    pub(crate) retired_session_floor: Option<SessionId>,
}

impl Default for SupervisionSnapshot {
    fn default() -> Self {
        Self {
            version: LEDGER_VERSION,
            active_sessions: BTreeMap::new(),
            start_receipts: BTreeMap::new(),
            start_receipt_floor: None,
            retired_sessions: BTreeMap::new(),
            retired_session_floor: None,
        }
    }
}

impl SupervisionSnapshot {
    pub(crate) fn ensure_valid(&self) -> Result<(), CoreError> {
        if self.version != LEDGER_VERSION {
            return Err(CoreError::Supervision("unsupported ledger version"));
        }
        if let Some(floor) = self.start_receipt_floor {
            floor
                .ensure_valid()
                .map_err(|_| CoreError::Supervision("invalid start receipt floor"))?;
        }
        if let Some(floor) = self.retired_session_floor {
            floor
                .ensure_valid()
                .map_err(|_| CoreError::Supervision("invalid retired session floor"))?;
        }
        for (session_id, active) in &self.active_sessions {
            session_id
                .ensure_valid()
                .map_err(|_| CoreError::Supervision("invalid active session ID"))?;
            if active.session_id != *session_id {
                return Err(CoreError::Supervision("mismatched active session ID"));
            }
            if self.retired_sessions.contains_key(session_id) {
                return Err(CoreError::Supervision("session is both active and retired"));
            }
            for runtime in &active.runtimes {
                RuntimeProcessId::parse(runtime.process_id.clone())
                    .map_err(|_| CoreError::Supervision("invalid persisted process ID"))?;
                runtime
                    .identity
                    .ensure_valid()
                    .map_err(|_| CoreError::Supervision("invalid persisted runtime identity"))?;
            }
        }
        for (key, receipt) in &self.start_receipts {
            key.ensure_valid()
                .map_err(|_| CoreError::Supervision("invalid start receipt key"))?;
            receipt
                .session_id
                .ensure_valid()
                .map_err(|_| CoreError::Supervision("invalid start receipt session ID"))?;
        }
        for session_id in self.retired_sessions.keys() {
            session_id
                .ensure_valid()
                .map_err(|_| CoreError::Supervision("invalid retired session ID"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciledRuntime {
    pub process_id: String,
    pub outcome: RuntimeReconcileOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciledSession {
    pub session_id: SessionId,
    pub backend: BackendKind,
    pub phase: ActiveSessionPhase,
    pub runtimes: Vec<ReconciledRuntime>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconciliationReport {
    pub sessions: Vec<ReconciledSession>,
}
