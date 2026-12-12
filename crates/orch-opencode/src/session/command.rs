use std::sync::atomic::Ordering;

use gatehouse_wire::{ApprovalDecision, EnsureValid, HarnessCommand};
use orch_driver::DriverError;
use orch_opencode_wire::{PermissionReply, PermissionResponse, QuestionReply};

use super::OpenCodeSession;
use super::state::PendingRequest;
use crate::error;

impl OpenCodeSession {
    pub(super) async fn send_command(&self, command: HarnessCommand) -> Result<(), DriverError> {
        command.ensure_valid()?;
        if self.is_closed.load(Ordering::SeqCst) {
            return Err(DriverError::Closed(gatehouse_wire::HarnessKind::OpenCode));
        }
        match command {
            HarnessCommand::SendMessage { turn_id, text } => {
                self.send_turn(turn_id, &text, &[]).await
            }
            HarnessCommand::SendRichMessage {
                turn_id,
                text,
                images,
            } => self.send_turn(turn_id, &text, &images).await,
            HarnessCommand::SelectModel { model } => self.select_model(model).await,
            HarnessCommand::SetPlanMode { enabled } => self.select_plan(enabled).await,
            HarnessCommand::SelectEffort { effort } => self.select_effort(effort).await,
            HarnessCommand::SetApprovalPolicy { policy } => self.select_policy(policy).await,
            HarnessCommand::RespondApproval {
                request_id,
                decision,
            } => {
                let pending = self
                    .mapping
                    .lock()
                    .await
                    .pending(request_id)
                    .ok_or_else(|| error::protocol("approval request is not pending"))?;
                let PendingRequest::Approval { provider_id } = pending else {
                    return Err(error::protocol("request does not identify an approval"));
                };
                let response = match decision {
                    ApprovalDecision::AllowOnce => PermissionResponse::Once,
                    ApprovalDecision::AllowSession => PermissionResponse::Always,
                    ApprovalDecision::Deny => PermissionResponse::Reject,
                };
                self.http
                    .reply_permission(
                        &self.directory,
                        &provider_id,
                        &PermissionReply { reply: response },
                    )
                    .await?;
                self.mapping.lock().await.complete_pending(request_id);
                Ok(())
            }
            HarnessCommand::RespondUserInput { request_id, value } => {
                let pending = self
                    .mapping
                    .lock()
                    .await
                    .pending(request_id)
                    .ok_or_else(|| error::protocol("user-input request is not pending"))?;
                let PendingRequest::Question { provider_id, count } = pending else {
                    return Err(error::protocol(
                        "request does not identify a user-input question",
                    ));
                };
                let reply = QuestionReply::repeated(value, count).map_err(error::wire)?;
                self.http
                    .reply_question(&self.directory, &provider_id, &reply)
                    .await?;
                self.mapping.lock().await.complete_pending(request_id);
                Ok(())
            }
            HarnessCommand::Interrupt => {
                self.http
                    .abort(&self.directory, self.provider_id.as_str())
                    .await
            }
            HarnessCommand::Terminate => self.terminate().await,
            HarnessCommand::SteerMessage { .. } => Err(DriverError::Unsupported {
                harness: gatehouse_wire::HarnessKind::OpenCode,
                operation: "in-turn steering",
            }),
            HarnessCommand::Resize { .. } => Err(DriverError::Unsupported {
                harness: gatehouse_wire::HarnessKind::OpenCode,
                operation: "terminal resize",
            }),
            HarnessCommand::RespondNetworkPrompt { .. } => Err(DriverError::Unsupported {
                harness: gatehouse_wire::HarnessKind::OpenCode,
                operation: "network prompt responses are handled by the orchestrator",
            }),
        }
    }
}

impl OpenCodeSession {
    async fn send_turn(
        &self,
        turn_id: gatehouse_wire::TurnId,
        text: &str,
        images: &[gatehouse_wire::ImageAttachment],
    ) -> Result<(), DriverError> {
        if self.model_events.lock().await.len() >= 128 {
            return Err(error::protocol("model event queue is full"));
        }
        let agent = {
            let mut mapping = self.mapping.lock().await;
            mapping.begin_turn(turn_id)?;
            mapping
                .is_plan
                .then_some(orch_opencode_wire::PromptAgent::Plan)
        };
        let model = self.model.lock().await.clone();
        let result = self
            .http
            .prompt(
                &self.directory,
                self.provider_id.as_str(),
                text,
                orch_opencode_wire::PromptRequest {
                    parts: Vec::new(),
                    model: model.clone(),
                    variant: *self.effort.lock().await,
                    agent,
                },
                images,
            )
            .await;
        if result.is_err() {
            self.mapping.lock().await.cancel_turn(turn_id);
        } else if let Some(model) = model
            && self.is_model_requested.load(Ordering::SeqCst)
        {
            let selected = self.model.lock().await;
            if selected.as_ref() == Some(&model) {
                self.is_model_requested.store(false, Ordering::SeqCst);
            }
            self.model_events
                .lock()
                .await
                .push_back(gatehouse_wire::HarnessEvent::ModelChanged {
                    model: format!("{}/{}", model.provider_id, model.model_id),
                });
            self.model_changed.notify_one();
        }
        result
    }
}
