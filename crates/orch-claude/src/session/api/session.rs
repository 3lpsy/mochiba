use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{EnsureValid, HarnessCommand, HarnessEvent, HarnessKind, SessionId};
use orch_driver::{DriverError, HarnessSession};
use orch_runtime::{RunningProcess, ensure_process_terminated};
use tokio::sync::Mutex;

use crate::session::controls::Controls;
use crate::session::state::{ReaderState, SessionState};

pub(crate) struct ClaudeSession {
    pub(super) session_id: SessionId,
    pub(super) process: Arc<dyn RunningProcess>,
    pub(super) max_line_bytes: usize,
    pub(super) termination_grace: Duration,
    pub(in crate::session) state: Mutex<SessionState>,
    pub(in crate::session) models: Mutex<std::collections::BTreeMap<String, String>>,
    pub(in crate::session) catalog_request: Mutex<Option<String>>,
    pub(in crate::session) controls: Mutex<Controls>,
    pub(super) reader: Mutex<ReaderState>,
    pub(super) termination: Mutex<()>,
}

impl ClaudeSession {
    pub fn new(
        session_id: SessionId,
        process: Arc<dyn RunningProcess>,
        max_line_bytes: usize,
        termination_grace: Duration,
    ) -> Result<Self, DriverError> {
        let reader = ReaderState::new(max_line_bytes)?;
        drain_stderr(process.clone());
        Ok(Self {
            session_id,
            process,
            max_line_bytes,
            termination_grace,
            state: Mutex::new(SessionState::default()),
            models: Mutex::new(std::collections::BTreeMap::new()),
            catalog_request: Mutex::new(None),
            controls: Mutex::new(Controls::default()),
            reader: Mutex::new(reader),
            termination: Mutex::new(()),
        })
    }
}

#[async_trait]
impl HarnessSession for ClaudeSession {
    fn harness(&self) -> HarnessKind {
        HarnessKind::Claude
    }

    fn session_id(&self) -> SessionId {
        self.session_id
    }

    async fn send(&self, command: HarnessCommand) -> Result<(), DriverError> {
        command.ensure_valid()?;
        if command != HarnessCommand::Terminate {
            self.state.lock().await.ensure_open()?;
        }
        match command {
            HarnessCommand::SendMessage { turn_id, text } => {
                self.send_message(turn_id, &text, &[]).await
            }
            HarnessCommand::SendRichMessage {
                turn_id,
                text,
                images,
            } => self.send_message(turn_id, &text, &images).await,
            HarnessCommand::SelectModel { model } => self.select_model(model).await,
            command @ (HarnessCommand::SelectEffort { .. }
            | HarnessCommand::SetPlanMode { .. }
            | HarnessCommand::SetApprovalPolicy { .. }) => self.set_controls(command).await,
            HarnessCommand::RespondApproval {
                request_id,
                decision,
            } => self.respond_approval(request_id, decision).await,
            HarnessCommand::Interrupt => self.interrupt().await,
            HarnessCommand::Terminate => self.ensure_terminated().await,
            HarnessCommand::RespondUserInput { .. } => Err(DriverError::Unsupported {
                harness: HarnessKind::Claude,
                operation: "provider-native user dialogs",
            }),
            HarnessCommand::SteerMessage { turn_id, text } => self.steer(turn_id, &text).await,
            HarnessCommand::Resize { .. } => Err(DriverError::Unsupported {
                harness: HarnessKind::Claude,
                operation: "terminal resize in stream-json mode",
            }),
            HarnessCommand::RespondNetworkPrompt { .. } => Err(DriverError::Unsupported {
                harness: HarnessKind::Claude,
                operation: "network prompt responses are handled by the orchestrator",
            }),
        }
    }

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        self.read_next().await
    }

    async fn suspend(&self) -> Result<(), DriverError> {
        self.process
            .signal(orch_runtime::ProcessSignal::Suspend)
            .await
            .map_err(DriverError::from)
    }

    async fn resume(&self) -> Result<(), DriverError> {
        self.process
            .signal(orch_runtime::ProcessSignal::Resume)
            .await
            .map_err(DriverError::from)
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError> {
        let _termination = self.termination.lock().await;
        if self.state.lock().await.close() {
            return Ok(());
        }
        if let Err(error) =
            ensure_process_terminated(self.process.as_ref(), self.termination_grace).await
        {
            self.state.lock().await.reopen();
            return Err(error.into());
        }
        Ok(())
    }
}

fn drain_stderr(process: Arc<dyn RunningProcess>) {
    tokio::spawn(async move { while let Ok(Some(_)) = process.read_stderr().await {} });
}
