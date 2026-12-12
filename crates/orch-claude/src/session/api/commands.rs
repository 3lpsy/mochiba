use gatehouse_wire::{ApprovalDecision, HarnessKind, RequestId, TurnId};
use orch_claude_wire::ClaudeInput;
use orch_driver::DriverError;

use super::session::ClaudeSession;

impl ClaudeSession {
    pub(super) async fn send_message(
        &self,
        turn_id: TurnId,
        text: &str,
        images: &[gatehouse_wire::ImageAttachment],
    ) -> Result<(), DriverError> {
        let uuid = {
            let controls = self.controls.lock().await;
            if controls.is_plan_pending() {
                return Err(DriverError::context(
                    "plan",
                    "a plan mode change is pending",
                ));
            }
            self.state.lock().await.register_turn(turn_id)?
        };
        let input = match if images.is_empty() {
            ClaudeInput::user_message(&uuid, text)
        } else {
            ClaudeInput::rich_message(&uuid, text, images)
        } {
            Ok(input) => input,
            Err(error) => {
                self.state.lock().await.rollback_turn(turn_id);
                return Err(protocol_error(&error));
            }
        };
        if let Err(error) = self.write(input).await {
            self.state.lock().await.rollback_turn(turn_id);
            return Err(error);
        }
        Ok(())
    }

    pub(super) async fn steer(&self, expected: TurnId, text: &str) -> Result<(), DriverError> {
        let uuid = RequestId::new().to_string();
        let input = ClaudeInput::user_message(&uuid, text).map_err(|err| protocol_error(&err))?;
        let mut state = self.state.lock().await;
        state.register_steer(expected, uuid.clone())?;
        // Streaming input at the default priority lets the current tool batch finish.
        if let Err(error) = self.write(input).await {
            state.discard_steer(&uuid);
            return Err(error);
        }
        Ok(())
    }

    pub(super) async fn respond_approval(
        &self,
        request_id: RequestId,
        decision: ApprovalDecision,
    ) -> Result<(), DriverError> {
        let approval = self
            .state
            .lock()
            .await
            .take_approval(request_id)
            .ok_or_else(|| DriverError::context("request_id", "is not a pending approval"))?;
        let input = match decision {
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowSession => {
                ClaudeInput::allow_permission(
                    &approval.provider_request_id,
                    &approval.tool_use_id,
                    &approval.input,
                )
            }
            ApprovalDecision::Deny => ClaudeInput::deny_permission(
                &approval.provider_request_id,
                &approval.tool_use_id,
                "Denied by the authorized Gatehouse user",
            ),
        }
        .map_err(|error| protocol_error(&error))?;
        self.write(input).await
    }

    pub(super) async fn interrupt(&self) -> Result<(), DriverError> {
        let is_queued_cancelled = {
            let state = self.state.lock().await;
            state.ensure_open()?;
            state.is_capability_supported("interrupt_cancel_queued_v1")
        };
        let request_id = RequestId::new().to_string();
        let input = ClaudeInput::interrupt(&request_id, is_queued_cancelled)
            .map_err(|error| protocol_error(&error))?;
        self.write(input).await
    }

    pub(in crate::session) async fn write(&self, input: ClaudeInput) -> Result<(), DriverError> {
        let bytes = input
            .encode(self.max_line_bytes)
            .map_err(|error| protocol_error(&error))?;
        self.process.write_stdin(&bytes).await.map_err(Into::into)
    }
}

pub(in crate::session) fn protocol_error(error: &orch_claude_wire::ClaudeWireError) -> DriverError {
    DriverError::protocol(HarnessKind::Claude, error.to_string())
}
