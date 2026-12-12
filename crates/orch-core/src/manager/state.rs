use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use gatehouse_wire::{ActorId, HarnessKind, SessionAction, SessionId};
use orch_driver::DriverRegistry;
use tokio::sync::{Mutex, Notify};

use crate::paths::SessionPaths;
use crate::session::ManagedSession;
use crate::supervision::{PersistedActiveSession, SupervisionLedger, SupervisionSnapshot};
use crate::{BackendRegistry, OrchestratorPolicy};

pub(super) const MAX_RETAINED_FILESYSTEMS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartOutcome {
    pub session_id: SessionId,
    pub is_replayed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandOutcome {
    pub is_replayed: bool,
}

pub(super) enum SessionSlot {
    Starting { harness: HarnessKind },
    Running(Arc<ManagedSession>),
}

impl SessionSlot {
    pub(super) fn harness(&self) -> HarnessKind {
        match self {
            Self::Starting { harness } => *harness,
            Self::Running(session) => session.harness(),
        }
    }
}

#[derive(Clone)]
pub(super) struct RetainedFilesystem {
    pub(super) owner_id: ActorId,
    pub(super) allowed_actions: BTreeSet<SessionAction>,
    #[cfg(target_os = "linux")]
    pub(super) filesystem: Arc<orch_filesystem::LocalFilesystem>,
}

pub(super) struct ManagerState {
    pub(super) sessions: BTreeMap<SessionId, SessionSlot>,
    pub(super) starting_internal_ports: BTreeMap<SessionId, BTreeSet<u16>>,
    pub(super) pending_reconciliation: BTreeMap<SessionId, PersistedActiveSession>,
    pub(super) snapshot: SupervisionSnapshot,
    pub(super) retained_filesystems: BTreeMap<SessionId, RetainedFilesystem>,
    pub(super) retained_order: VecDeque<SessionId>,
    pub(super) is_stopping: bool,
}

impl ManagerState {
    pub(super) fn from_snapshot(snapshot: SupervisionSnapshot) -> Self {
        let pending_reconciliation = snapshot.active_sessions.clone();
        Self {
            sessions: BTreeMap::new(),
            starting_internal_ports: BTreeMap::new(),
            pending_reconciliation,
            snapshot,
            retained_filesystems: BTreeMap::new(),
            retained_order: VecDeque::new(),
            is_stopping: false,
        }
    }
}

#[derive(Clone)]
pub struct SessionManager {
    pub(super) usage: Arc<Mutex<orch_usage::Journal>>,
    pub(super) ledger: Arc<SupervisionLedger>,
    pub(super) policy: OrchestratorPolicy,
    pub(super) drivers: DriverRegistry,
    pub(super) backends: BackendRegistry,
    pub(super) paths: SessionPaths,
    pub(super) state: Arc<Mutex<ManagerState>>,
    pub(super) state_changed: Arc<Notify>,
    pub(super) reconcile: Arc<Mutex<()>>,
    pub(super) shutdown: Arc<Mutex<()>>,
    pub(super) session_attachments: Option<Arc<dyn crate::SessionAttachmentSource>>,
    pub(super) is_service_tunnels_enabled: bool,
    pub(super) reserved_loopback_ports: BTreeSet<u16>,
}
