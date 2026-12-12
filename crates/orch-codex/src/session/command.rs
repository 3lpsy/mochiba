use std::sync::atomic::Ordering;

use gatehouse_wire::{EnsureValid, HarnessCommand};
use orch_codex_wire::{
    InteractionKind, RpcRequest, RpcResponse, TurnInterruptParams, TurnStartParams,
    approval_result, mcp_input_result, user_input_result,
};
use orch_driver::DriverError;
use orch_runtime::ensure_process_terminated;

use crate::session::CodexSession;
use crate::version::harness;

impl CodexSession {
    pub(super) async fn send_command(&self, command: HarnessCommand) -> Result<(), DriverError> {
        command.ensure_valid()?;
        if self.is_terminated.load(Ordering::SeqCst) {
            return Err(DriverError::Closed(harness()));
        }
        match command {
            HarnessCommand::SendMessage { turn_id, text } => {
                self.send_turn(turn_id, text, vec![]).await
            }
            HarnessCommand::SendRichMessage {
                turn_id,
                text,
                images,
            } => self.send_turn(turn_id, text, images).await,
            HarnessCommand::SelectModel { model } => {
                let mut events = self.events.lock().await;
                if events.len() >= 126 {
                    return Err(DriverError::protocol(
                        harness(),
                        "model event queue is full",
                    ));
                }
                let mut state = self.state.lock().await;
                if !state.controls.is_model_switch_supported(&model) {
                    return Err(DriverError::context(
                        "model",
                        "cannot restore default effort for this model; start a new session",
                    ));
                }
                state.controls.model = Some(model.clone());
                state.controls.effort = None;
                events.push_back(gatehouse_wire::HarnessEvent::ModelChanged { model });
                events.push_back(gatehouse_wire::HarnessEvent::EffortChanged { effort: None });
                self.events_changed.notify_one();
                Ok(())
            }
            HarnessCommand::SetPlanMode { enabled } => self.select_plan(enabled).await,
            HarnessCommand::SelectEffort { effort } => self.select_effort(effort).await,
            HarnessCommand::SetApprovalPolicy { policy } => self.select_policy(policy).await,
            HarnessCommand::RespondApproval {
                request_id,
                decision,
            } => self.respond_approval(request_id, decision).await,
            HarnessCommand::RespondUserInput { request_id, value } => {
                self.respond_input(request_id, &value).await
            }
            HarnessCommand::SteerMessage { turn_id, text } => self.send_steer(turn_id, text).await,
            HarnessCommand::Interrupt => self.send_interrupt().await,
            HarnessCommand::Terminate => self.terminate().await,
            HarnessCommand::Resize { .. } => Err(DriverError::Unsupported {
                harness: harness(),
                operation: "terminal resize",
            }),
            HarnessCommand::RespondNetworkPrompt { .. } => Err(DriverError::Unsupported {
                harness: harness(),
                operation: "network prompt responses are handled by the orchestrator",
            }),
        }
    }

    async fn send_turn(
        &self,
        turn_id: gatehouse_wire::TurnId,
        text: String,
        images: Vec<gatehouse_wire::ImageAttachment>,
    ) -> Result<(), DriverError> {
        let mut params = if images.is_empty() {
            TurnStartParams::text(&self.provider_thread_id, turn_id.to_string(), text)
        } else {
            TurnStartParams::rich(&self.provider_thread_id, turn_id, text, images)
        }
        .map_err(protocol_error)?;
        let request_id = {
            let mut state = self.state.lock().await;
            let id = state.start_turn(turn_id)?;
            params.model = state.controls.model.clone();
            params.effort = state.controls.effective_effort();
            params.collaboration_mode =
                state
                    .controls
                    .plan_mode
                    .zip(params.model.clone())
                    .map(|(enabled, model)| {
                        orch_codex_wire::CollaborationMode::new(enabled, model, params.effort)
                    });
            state.controls.is_effort_applied |= params.effort.is_some();
            params.approval_policy = Some(crate::bootstrap::approval_policy(state.controls.policy));
            params.sandbox_policy = Some(state.controls.sandbox());
            id
        };
        let request =
            RpcRequest::new("turn/start", request_id.clone(), params).map_err(protocol_error)?;
        if let Err(error) = self.protocol.send(&request).await {
            self.state.lock().await.rollback_turn(&request_id);
            return Err(error);
        }
        Ok(())
    }

    async fn send_steer(
        &self,
        turn_id: gatehouse_wire::TurnId,
        text: String,
    ) -> Result<(), DriverError> {
        let (id, provider) = self.state.lock().await.steer(turn_id)?;
        let params = orch_codex_wire::TurnSteerParams {
            thread_id: &self.provider_thread_id,
            expected_turn_id: &provider,
            input: [orch_codex_wire::UserInput::Text { text }],
        };
        let request = RpcRequest::new("turn/steer", id.clone(), params).map_err(protocol_error)?;
        if let Err(error) = self.protocol.send(&request).await {
            self.state.lock().await.discard_request(&id);
            return Err(error);
        }
        Ok(())
    }

    async fn send_interrupt(&self) -> Result<(), DriverError> {
        let (request_id, provider_turn_id) = self.state.lock().await.interrupt()?;
        let params = TurnInterruptParams::new(&self.provider_thread_id, provider_turn_id)
            .map_err(protocol_error)?;
        let request = RpcRequest::new("turn/interrupt", request_id.clone(), params)
            .map_err(protocol_error)?;
        if let Err(error) = self.protocol.send(&request).await {
            self.state.lock().await.discard_request(&request_id);
            return Err(error);
        }
        Ok(())
    }

    async fn respond_approval(
        &self,
        request_id: gatehouse_wire::RequestId,
        decision: gatehouse_wire::ApprovalDecision,
    ) -> Result<(), DriverError> {
        let pending = self
            .state
            .lock()
            .await
            .interaction(request_id)
            .ok_or_else(|| DriverError::protocol(harness(), "approval request is not pending"))?;
        let result = approval_result(&pending.kind, decision).map_err(protocol_error)?;
        self.protocol
            .send(&RpcResponse {
                id: pending.provider_id,
                result,
            })
            .await?;
        self.state.lock().await.remove_interaction(request_id);
        Ok(())
    }

    async fn respond_input(
        &self,
        request_id: gatehouse_wire::RequestId,
        value: &str,
    ) -> Result<(), DriverError> {
        let pending = self
            .state
            .lock()
            .await
            .interaction(request_id)
            .ok_or_else(|| DriverError::protocol(harness(), "input request is not pending"))?;
        let result = match &pending.kind {
            InteractionKind::ToolUserInput { question_ids } => {
                user_input_result(question_ids, value).map_err(protocol_error)?
            }
            InteractionKind::McpElicitation => mcp_input_result(value).map_err(protocol_error)?,
            _ => {
                return Err(DriverError::protocol(
                    harness(),
                    "request does not accept user input",
                ));
            }
        };
        self.protocol
            .send(&RpcResponse {
                id: pending.provider_id,
                result,
            })
            .await?;
        self.state.lock().await.remove_interaction(request_id);
        Ok(())
    }

    pub(super) async fn terminate(&self) -> Result<(), DriverError> {
        let _termination = self.termination.lock().await;
        if self.is_terminated.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        if self.state.lock().await.active_provider_turn().is_some() {
            let _ = self.send_interrupt().await;
        }
        let process = self.protocol.process();
        if let Err(error) =
            ensure_process_terminated(process.as_ref(), self.termination_grace).await
        {
            self.is_terminated.store(false, Ordering::SeqCst);
            return Err(error.into());
        }
        Ok(())
    }
}

fn protocol_error(error: impl std::fmt::Display) -> DriverError {
    DriverError::protocol(harness(), error.to_string())
}
