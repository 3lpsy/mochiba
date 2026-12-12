use gatehouse_wire::{
    CounterMode, EnsureValid, HarnessEvent, SessionStatus, TokenCounts, UsageObservation,
    UsageSource,
};
use orch_codex_wire::{CodexNotification, IncomingMessage, RpcId, TurnResponse};
use orch_driver::DriverError;
use serde_json::Value;

use crate::session::CodexSession;
use crate::session::state::PendingRequest;
use crate::version::harness;

impl CodexSession {
    pub(super) async fn read_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        loop {
            if let Some(event) = self.events.lock().await.pop_front() {
                event.ensure_valid()?;
                return Ok(Some(event));
            }
            let message = if let Some(message) = self.inbound.lock().await.pop_front() {
                Some(message)
            } else {
                tokio::select! {
                    () = self.events_changed.notified() => continue,
                    message = self.protocol.next() => message?,
                }
            };
            let Some(message) = message else {
                return if self.state.lock().await.mark_disconnected() {
                    Ok(Some(HarnessEvent::Status {
                        status: SessionStatus::Disconnected,
                    }))
                } else {
                    Ok(None)
                };
            };
            if let Some(event) = self.handle_message(message).await? {
                event.ensure_valid()?;
                return Ok(Some(event));
            }
        }
    }

    async fn handle_message(
        &self,
        message: IncomingMessage,
    ) -> Result<Option<HarnessEvent>, DriverError> {
        match message {
            IncomingMessage::Response { id, result } => self.handle_response(id, result).await,
            IncomingMessage::Error { id, error } => {
                let pending = self.take_pending(&id).await?;
                self.state.lock().await.fail_request(pending);
                if let PendingRequest::TurnStart { turn_id } = pending {
                    self.events
                        .lock()
                        .await
                        .push_back(HarnessEvent::TurnCompleted {
                            turn_id,
                            is_success: false,
                            summary: Some("Codex rejected the turn before it started.".into()),
                        });
                }
                tracing::warn!(
                    rpc_code = error.code,
                    "Codex rejected a session RPC request"
                );
                Ok(Some(HarnessEvent::Error {
                    code: format!("codex_rpc_{}", error.code),
                    message: error.message,
                    is_retryable: error.code == -32_001,
                }))
            }
            IncomingMessage::Notification { method, params } => {
                self.handle_notification(method, params).await
            }
            IncomingMessage::Request(request) => self.handle_interaction(request).await,
        }
    }

    async fn handle_response(
        &self,
        id: RpcId,
        result: Value,
    ) -> Result<Option<HarnessEvent>, DriverError> {
        let pending = self.take_pending(&id).await?;
        match pending {
            PendingRequest::TurnStart { .. } => {
                let response = TurnResponse::parse(result).map_err(protocol_error)?;
                self.state
                    .lock()
                    .await
                    .accept_turn_response(pending, &response)?;
            }
            PendingRequest::Steer { turn_id } => {
                let provider = result
                    .get("turnId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| DriverError::protocol(harness(), "missing steered turn ID"))?;
                if !self.state.lock().await.is_matching_turn(provider, turn_id) {
                    return Err(DriverError::protocol(harness(), "steered turn ID changed"));
                }
            }
            PendingRequest::Interrupt => {
                if !result.is_object() {
                    return Err(DriverError::protocol(
                        harness(),
                        "interrupt response must be an object",
                    ));
                }
            }
        }
        Ok(None)
    }

    async fn take_pending(&self, id: &RpcId) -> Result<PendingRequest, DriverError> {
        self.state
            .lock()
            .await
            .take_request(id)
            .ok_or_else(|| DriverError::protocol(harness(), "received an unknown response id"))
    }

    async fn handle_notification(
        &self,
        method: String,
        params: Value,
    ) -> Result<Option<HarnessEvent>, DriverError> {
        let notification = CodexNotification::parse(method, params).map_err(protocol_error)?;
        match notification {
            CodexNotification::TurnStarted(turn) => {
                self.ensure_thread(&turn.thread_id)?;
                self.state
                    .lock()
                    .await
                    .correlate_turn(&turn.provider_turn_id)?;
                Ok(Some(HarnessEvent::Status {
                    status: SessionStatus::Running,
                }))
            }
            CodexNotification::TurnCompleted(turn) => {
                self.ensure_thread(&turn.thread_id)?;
                let turn_id = self
                    .state
                    .lock()
                    .await
                    .complete_turn(&turn.provider_turn_id)?;
                Ok(Some(HarnessEvent::TurnCompleted {
                    turn_id,
                    is_success: turn.status == "completed",
                    summary: turn.error_message,
                }))
            }
            CodexNotification::TextDelta {
                thread_id,
                provider_turn_id,
                text,
            } => {
                self.ensure_thread(&thread_id)?;
                let turn_id = self.state.lock().await.correlate_turn(&provider_turn_id)?;
                Ok(Some(HarnessEvent::TextDelta { turn_id, text }))
            }
            CodexNotification::ReasoningDelta {
                thread_id,
                provider_turn_id,
                text,
            } => {
                self.ensure_thread(&thread_id)?;
                let turn_id = self.state.lock().await.correlate_turn(&provider_turn_id)?;
                Ok(Some(HarnessEvent::ReasoningDelta { turn_id, text }))
            }
            CodexNotification::ItemStarted(item) => self.item_event(item, false).await.map(Some),
            CodexNotification::ItemCompleted(item) => self.item_event(item, true).await.map(Some),
            CodexNotification::Usage(usage) => self.usage_event(usage).await,
            CodexNotification::Error {
                thread_id,
                provider_turn_id,
                message,
                is_retryable,
            } => {
                self.ensure_thread(&thread_id)?;
                self.state.lock().await.correlate_turn(&provider_turn_id)?;
                Ok(Some(HarnessEvent::Error {
                    code: "codex_turn_error".to_owned(),
                    message,
                    is_retryable,
                }))
            }
            CodexNotification::Unknown { method, params } => {
                if method == "serverRequest/resolved" {
                    self.resolve_interaction(&params).await?;
                }
                Ok(Some(HarnessEvent::Opaque {
                    provider_type: method,
                    payload: params,
                }))
            }
        }
    }

    async fn usage_event(
        &self,
        usage: orch_codex_wire::UsageUpdate,
    ) -> Result<Option<HarnessEvent>, DriverError> {
        self.ensure_thread(&usage.thread_id)?;
        let turn_id = self
            .state
            .lock()
            .await
            .correlate_turn(&usage.provider_turn_id)?;
        self.events
            .lock()
            .await
            .push_back(HarnessEvent::UsageObserved {
                turn_id,
                observation: UsageObservation {
                    source: UsageSource::Codex,
                    scope_id: usage.thread_id.clone(),
                    epoch: usage.thread_id.clone(),
                    mode: CounterMode::Cumulative,
                    is_final: false,
                    tokens: TokenCounts {
                        input: Some(usage.input_tokens),
                        output: Some(usage.output_tokens),
                        cache_read: usage.cache_read,
                        reasoning: usage.reasoning,
                        is_cache_included_in_input: true,
                        is_reasoning_included_in_output: true,
                        ..TokenCounts::default()
                    },
                },
            });
        Ok(Some(HarnessEvent::Usage {
            turn_id,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        }))
    }

    pub(super) fn ensure_thread(&self, thread_id: &str) -> Result<(), DriverError> {
        if thread_id == self.provider_thread_id {
            Ok(())
        } else {
            Err(DriverError::protocol(
                harness(),
                "received an event for a different thread",
            ))
        }
    }
}

fn protocol_error(error: impl std::fmt::Display) -> DriverError {
    DriverError::protocol(harness(), error.to_string())
}
