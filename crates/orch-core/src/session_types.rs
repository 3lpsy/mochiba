use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use gatehouse_wire::{ActorId, HarnessEvent, HarnessKind, SessionAction, SessionId};
use tokio::sync::{Notify, mpsc};

pub(crate) struct SessionAssignment {
    pub git_pool: Option<PathBuf>,
    pub checkpoint_rules: Option<mochiba_checkpoint::CaptureRules>,
    pub workspace_prepared: Option<gatehouse_wire::WorkspacePrepared>,
    pub session_attachments: Option<Arc<dyn crate::SessionAttachmentSource>>,
    pub session_id: SessionId,
    pub profile_id: gatehouse_wire::ProfileId,
    pub owner_id: ActorId,
    pub harness: HarnessKind,
    pub allowed_actions: BTreeSet<SessionAction>,
}

pub(crate) struct EventStreamState {
    pub(crate) initial: Option<HarnessEvent>,
    pub pending: Option<gatehouse_wire::EventEnvelope>,
    pub is_failure_status_emitted: bool,
    pub(crate) driver_events:
        mpsc::Receiver<Result<Option<HarnessEvent>, orch_driver::DriverError>>,
    pub(crate) driver_demand: Arc<Notify>,
    pub(crate) driver_requested: bool,
    pub(crate) network_events: Option<mpsc::Receiver<HarnessEvent>>,
    pub(crate) driver_closed: bool,
}
