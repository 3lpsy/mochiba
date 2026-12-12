use async_trait::async_trait;
use gatehouse_wire::{
    ApprovalDecision, EnsureValid, HarnessCommand, HarnessEvent, HarnessKind, SessionId,
};
use orch_acp_wire::Frame;
use orch_driver::{DriverError, HarnessSession};
use orch_runtime::{ProcessSignal, ensure_process_terminated};
use serde_json::json;

use super::state::{AcpSession, Control};
use crate::handshake::{select_model, set_mode};
use crate::transport::{HARNESS, invalid};

#[async_trait]
impl HarnessSession for AcpSession {
    fn harness(&self) -> HarnessKind {
        HARNESS
    }

    fn session_id(&self) -> SessionId {
        self.id
    }

    async fn send(&self, command: HarnessCommand) -> Result<(), DriverError> {
        command.ensure_valid()?;
        match command {
            HarnessCommand::SendMessage { turn_id, text } => {
                self.prompt(turn_id, text, Vec::new()).await
            }
            HarnessCommand::SendRichMessage {
                turn_id,
                text,
                images,
            } => self.prompt(turn_id, text, images).await,
            HarnessCommand::RespondApproval {
                request_id,
                decision,
            } => {
                let mut state = self.state.lock().await;
                let permission = state
                    .permissions
                    .remove(&request_id)
                    .ok_or_else(|| invalid("approval no longer pending"))?;
                let allowed = decision != ApprovalDecision::Deny;
                let allow_session = decision == ApprovalDecision::AllowSession;
                self.io
                    .reply(
                        &permission.rpc_id,
                        permission.result_with_session(allowed, allow_session),
                    )
                    .await
            }
            HarnessCommand::Interrupt => {
                let mut state = self.state.lock().await;
                if state.turn.is_none() {
                    return Err(invalid("no active turn"));
                }
                self.io
                    .send(json!({
                        "jsonrpc": "2.0",
                        "method": "session/cancel",
                        "params": { "sessionId": self.provider.as_str() }
                    }))
                    .await?;
                state.cancelling = true;
                for (_, permission) in std::mem::take(&mut state.permissions) {
                    self.io
                        .reply(
                            &permission.rpc_id,
                            json!({"outcome": {"outcome": "cancelled"}}),
                        )
                        .await?;
                }
                Ok(())
            }
            HarnessCommand::SelectModel { model } => {
                let mut state = self.state.lock().await;
                if state.turn.is_some() || state.pending_control.is_some() {
                    return Err(invalid("model change requires an idle session"));
                }
                let id = state.next_id()?;
                select_model(&self.io, id, &self.provider, &state.models, &model).await?;
                state.pending_control = Some((id, Control::Model(model)));
                Ok(())
            }
            HarnessCommand::SetPlanMode { enabled } => {
                let mut state = self.state.lock().await;
                if !self.supports_plan || state.turn.is_some() || state.pending_control.is_some() {
                    return Err(invalid(
                        "plan mode requires an idle session offering plan and default modes",
                    ));
                }
                let id = state.next_id()?;
                set_mode(&self.io, id, &self.provider, enabled).await?;
                state.pending_control = Some((id, Control::Plan(enabled)));
                Ok(())
            }
            HarnessCommand::Terminate => self.ensure_terminated().await,
            HarnessCommand::RespondNetworkPrompt { .. } => Err(DriverError::Unsupported {
                harness: HARNESS,
                operation: "network prompt responses are handled by the orchestrator",
            }),
            _ => Err(DriverError::Unsupported {
                harness: HARNESS,
                operation: "control unavailable on this ACP session",
            }),
        }
    }

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        if let Some(event) = self.state.lock().await.queued.pop_front() {
            return Ok(Some(event));
        }
        loop {
            let event = match self.io.next().await? {
                None => return Ok(None),
                Some(Frame::Result { id, result }) => Some(self.response(id, Some(result)).await?),
                Some(Frame::Error { id, .. }) => Some(self.response(id, None).await?),
                Some(Frame::Notification { method, params }) if method == "session/update" => {
                    if params["sessionId"] != self.provider.as_str() {
                        return Err(invalid("update belongs to a different session"));
                    }
                    let turn = self.state.lock().await.turn.map(|(id, _)| id);
                    turn.map(|id| {
                        crate::updates::normalize(id, self.provider.as_str(), &params["update"])
                    })
                    .transpose()?
                    .flatten()
                }
                Some(Frame::Notification { .. }) => None,
                Some(Frame::Request { method, id, params })
                    if method == "session/request_permission" =>
                {
                    self.permission(id, &params).await?
                }
                Some(Frame::Request { id, .. }) => {
                    self.io.unsupported(&id).await?;
                    None
                }
            };
            if let Some(event) = event {
                event.ensure_valid()?;
                return Ok(Some(event));
            }
        }
    }

    async fn suspend(&self) -> Result<(), DriverError> {
        self.io.process.signal(ProcessSignal::Suspend).await?;
        Ok(())
    }

    async fn resume(&self) -> Result<(), DriverError> {
        self.io.process.signal(ProcessSignal::Resume).await?;
        Ok(())
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError> {
        ensure_process_terminated(self.io.process.as_ref(), self.grace).await?;
        Ok(())
    }
}
