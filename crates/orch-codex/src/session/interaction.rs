use gatehouse_wire::{HarnessEvent, RequestId};
use orch_codex_wire::{InteractionKind, RpcId, ServerInteraction, error_response};
use orch_driver::DriverError;
use serde_json::Value;

use crate::session::CodexSession;
use crate::session::state::PendingInteraction;
use crate::version::harness;

impl CodexSession {
    pub(super) async fn handle_interaction(
        &self,
        request: ServerInteraction,
    ) -> Result<Option<HarnessEvent>, DriverError> {
        if matches!(request.kind, InteractionKind::Unsupported) {
            let response = error_response(&request.id, -32_601, "Method not supported")
                .map_err(protocol_error)?;
            self.protocol.send(&response).await?;
            return Ok(Some(HarnessEvent::Error {
                code: "codex_unsupported_request".to_owned(),
                message: format!("Codex requested unsupported method {}", request.method),
                is_retryable: false,
            }));
        }
        if let Some(thread_id) = &request.thread_id {
            self.ensure_thread(thread_id)?;
        }
        let turn_id = match &request.provider_turn_id {
            Some(provider_id) => Some(self.state.lock().await.correlate_turn(provider_id)?),
            None => None,
        };
        let request_id = RequestId::new();
        let summary = request.summary();
        self.state.lock().await.add_interaction(
            request_id,
            PendingInteraction {
                provider_id: request.id.clone(),
                kind: request.kind.clone(),
            },
        )?;
        let event = match request.kind {
            InteractionKind::CommandApproval
            | InteractionKind::FileApproval
            | InteractionKind::PermissionApproval { .. } => HarnessEvent::ApprovalRequested {
                request_id,
                turn_id,
                summary,
                details: request.params,
            },
            InteractionKind::ToolUserInput { .. } | InteractionKind::McpElicitation => {
                HarnessEvent::UserInputRequested {
                    request_id,
                    turn_id,
                    prompt: summary,
                }
            }
            InteractionKind::Unsupported => unreachable!(),
        };
        Ok(Some(event))
    }

    pub(super) async fn resolve_interaction(&self, params: &Value) -> Result<(), DriverError> {
        let request_id: RpcId = serde_json::from_value(
            params
                .get("requestId")
                .cloned()
                .ok_or_else(|| DriverError::protocol(harness(), "resolved request has no id"))?,
        )
        .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
        request_id.ensure_valid().map_err(protocol_error)?;
        self.state
            .lock()
            .await
            .resolve_provider_interaction(&request_id);
        Ok(())
    }
}

fn protocol_error(error: impl std::fmt::Display) -> DriverError {
    DriverError::protocol(harness(), error.to_string())
}
