use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{HarnessCommand, HarnessEvent, HarnessKind, SessionId};
use orch_codex_wire::IncomingMessage;
use orch_driver::{DriverError, HarnessSession};
use tokio::sync::{Mutex, Notify};

use crate::driver::session_capabilities;
use crate::protocol::Protocol;
use crate::session::state::SessionState;
use crate::version::harness;

pub(crate) struct CodexSession {
    pub(super) session_id: SessionId,
    pub(super) protocol: Arc<Protocol>,
    pub(super) provider_thread_id: String,
    pub(super) state: Mutex<SessionState>,
    pub(super) inbound: Mutex<VecDeque<IncomingMessage>>,
    pub(super) events: Mutex<VecDeque<HarnessEvent>>,
    pub(super) events_changed: Notify,
    pub(super) is_terminated: AtomicBool,
    pub(super) termination: Mutex<()>,
    pub(super) termination_grace: Duration,
}

impl CodexSession {
    pub(crate) fn new(
        session_id: SessionId,
        protocol: Arc<Protocol>,
        bootstrap: crate::bootstrap::Bootstrap,
        max_turns: Option<u32>,
        termination_grace: Duration,
    ) -> Self {
        let crate::bootstrap::Bootstrap {
            provider_session_id,
            models,
            controls,
            backlog: inbound,
        } = bootstrap;
        let provider_thread_id = provider_session_id.as_str().to_owned();
        let available = controls.available();
        let mut capabilities = session_capabilities(models);
        capabilities.planning_method = controls
            .model
            .as_ref()
            .map(|_| gatehouse_wire::PlanningMethod::CollaborationMode);
        let mut events = VecDeque::from([
            HarnessEvent::Ready {
                provider_session_id,
                capabilities,
            },
            available,
        ]);
        if controls.plan_mode == Some(true) {
            events.push_back(HarnessEvent::PlanModeChanged { enabled: true });
        }
        Self {
            session_id,
            protocol,
            provider_thread_id,
            state: Mutex::new(SessionState::new(max_turns, controls)),
            inbound: Mutex::new(inbound),
            events: Mutex::new(events),
            events_changed: Notify::new(),
            is_terminated: AtomicBool::new(false),
            termination: Mutex::new(()),
            termination_grace,
        }
    }
}

#[async_trait]
impl HarnessSession for CodexSession {
    fn harness(&self) -> HarnessKind {
        harness()
    }

    fn session_id(&self) -> SessionId {
        self.session_id
    }

    async fn send(&self, command: HarnessCommand) -> Result<(), DriverError> {
        self.send_command(command).await
    }

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        self.read_event().await
    }

    async fn suspend(&self) -> Result<(), DriverError> {
        self.protocol
            .process()
            .signal(orch_runtime::ProcessSignal::Suspend)
            .await
            .map_err(DriverError::from)
    }

    async fn resume(&self) -> Result<(), DriverError> {
        self.protocol
            .process()
            .signal(orch_runtime::ProcessSignal::Resume)
            .await
            .map_err(DriverError::from)
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError> {
        self.terminate().await
    }
}
