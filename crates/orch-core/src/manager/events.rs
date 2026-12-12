use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_wire::{ActorId, EnsureValid, EventEnvelope, HarnessEvent, SessionId, SessionStatus};

use super::state::SessionManager;
use crate::CoreError;

impl SessionManager {
    pub async fn next_event(
        &self,
        actor_id: ActorId,
        session_id: SessionId,
    ) -> Result<Option<EventEnvelope>, CoreError> {
        let session = self.running_session(session_id).await?;
        self.policy.authorize_observe(actor_id, &session)?;
        let mut stream = session.event_stream.lock().await;
        if stream.pending.is_none() {
            let event = if let Some(event) = stream.initial.take() {
                event
            } else if session.is_event_stream_failed() {
                if stream.is_failure_status_emitted {
                    return Ok(None);
                }
                stream.is_failure_status_emitted = true;
                HarnessEvent::Status {
                    status: SessionStatus::Failed,
                }
            } else {
                match next_multiplexed_event(&mut stream).await {
                    Ok(Some(event)) => {
                        if event.ensure_valid().is_ok() {
                            event
                        } else {
                            tracing::error!(%session_id, reason = "invalid_harness_event", "harness emitted an invalid event");
                            session.ensure_event_stream_failed();
                            stream_failure("invalid_harness_event")
                        }
                    }
                    Ok(None) => return Ok(None),
                    Err(error) => {
                        tracing::error!(%session_id, reason = driver_failure_reason(&error), "harness event stream failed");
                        session.ensure_event_stream_failed();
                        stream_failure("harness_stream_failed")
                    }
                }
            };
            if let HarnessEvent::Status {
                status: SessionStatus::Completed | SessionStatus::Failed,
            } = &event
            {
                session.ensure_stopped();
            }
            let emitted_at_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| CoreError::InvalidClock)?
                .as_millis()
                .try_into()
                .map_err(|_| CoreError::InvalidClock)?;
            stream.pending = Some(EventEnvelope {
                session_id,
                sequence: session.next_sequence(),
                emitted_at_unix_ms,
                event,
            });
        }
        let envelope = stream.pending.as_ref().expect("pending event installed");
        if let HarnessEvent::UsageObserved {
            turn_id,
            observation,
        } = &envelope.event
            && let Err(error) = self.usage.lock().await.append(
                session.owner_id(),
                orch_usage::UsageRecord {
                    session_id,
                    owner_id: session.owner_id(),
                    turn_id: *turn_id,
                    sequence: envelope.sequence,
                    observation: observation.clone(),
                },
            )
        {
            if matches!(error, orch_usage::UsageError::Full) {
                tracing::warn!(
                    %session_id,
                    sequence = envelope.sequence,
                    "usage journal full; retaining usage event for retry"
                );
            }
            return Err(error.into());
        }
        Ok(stream.pending.take())
    }
}

fn stream_failure(code: &str) -> HarnessEvent {
    HarnessEvent::Error {
        code: code.to_owned(),
        message: "The harness event stream failed. Start a new session; check orchestrator logs for details."
            .to_owned(),
        is_retryable: false,
    }
}

// Provider protocol messages may contain user content, so log a fixed category.
fn driver_failure_reason(error: &orch_driver::DriverError) -> &'static str {
    use orch_driver::DriverError;
    match error {
        DriverError::InvalidInput(_) | DriverError::InvalidContext { .. } => "invalid_driver_input",
        DriverError::Runtime(_) => "runtime_failure",
        DriverError::Protocol { .. } => "provider_protocol_failure",
        DriverError::Unsupported { .. } => "unsupported_operation",
        DriverError::Closed(_) => "provider_session_closed",
        DriverError::Timeout(_) => "provider_timeout",
        DriverError::Duplicate(_) | DriverError::Missing(_) => "driver_registry_error",
    }
}

// Multiplex cancel-safe network prompt and demand-driven driver pump channels fairly.
async fn next_multiplexed_event(
    stream: &mut crate::session::EventStreamState,
) -> Result<Option<HarnessEvent>, orch_driver::DriverError> {
    if stream.driver_closed {
        if let Some(network_rx) = stream.network_events.as_mut()
            && let Ok(event) = network_rx.try_recv()
        {
            return Ok(Some(event));
        }
        return Ok(None);
    }
    if !stream.driver_requested {
        stream.driver_requested = true;
        stream.driver_demand.notify_one();
    }
    if let Some(network_rx) = stream.network_events.as_mut() {
        tokio::select! {
            maybe_network = network_rx.recv() => {
                if let Some(event) = maybe_network {
                    return Ok(Some(event));
                }
                stream.network_events = None;
            }
            maybe_driver = stream.driver_events.recv() => {
                stream.driver_requested = false;
                return handle_driver_item(stream, maybe_driver);
            }
        }
    }
    let maybe_driver = stream.driver_events.recv().await;
    stream.driver_requested = false;
    handle_driver_item(stream, maybe_driver)
}

fn handle_driver_item(
    stream: &mut crate::session::EventStreamState,
    item: Option<Result<Option<HarnessEvent>, orch_driver::DriverError>>,
) -> Result<Option<HarnessEvent>, orch_driver::DriverError> {
    match item {
        Some(Ok(Some(event))) => Ok(Some(event)),
        Some(Err(error)) => {
            stream.driver_closed = true;
            Err(error)
        }
        Some(Ok(None)) | None => {
            stream.driver_closed = true;
            if let Some(network_rx) = stream.network_events.as_mut()
                && let Ok(event) = network_rx.try_recv()
            {
                return Ok(Some(event));
            }
            Ok(None)
        }
    }
}
