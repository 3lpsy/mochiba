use gatehouse_wire::{EnsureValid, HarnessEvent, RequestId, SessionStatus};
use orch_driver::DriverError;
use orch_opencode_wire::{EventData, OpenCodeEvent, ProviderStatus};

use super::parts::{map_delta, map_part};
use crate::session::state::{MappingState, PendingRequest};

pub(in crate::session) fn map_event(
    state: &mut MappingState,
    provider_session_id: &str,
    event: &OpenCodeEvent,
) -> Result<Vec<HarnessEvent>, DriverError> {
    if event
        .session_id()
        .is_some_and(|session_id| session_id != provider_session_id)
    {
        return Ok(Vec::new());
    }
    let mut output = match event.data() {
        EventData::PartDelta(delta) => map_delta(state, delta, event),
        EventData::PartUpdated(update) => map_part(state, &update.part, event),
        EventData::Status(update) => map_status(state, &update.status, event),
        EventData::Idle(_) => finish_turn(state, true),
        EventData::Error(provider_error) => {
            let mut output = vec![HarnessEvent::Error {
                code: provider_error.code.clone(),
                message: provider_error.message.clone(),
                is_retryable: provider_error.is_retryable,
            }];
            output.extend(finish_turn(state, false));
            output
        }
        EventData::Permission(permission) => {
            let request_id = RequestId::new();
            state.insert_pending(
                request_id,
                PendingRequest::Approval {
                    provider_id: permission.id.clone(),
                },
            )?;
            vec![
                HarnessEvent::Status {
                    status: SessionStatus::WaitingForApproval,
                },
                HarnessEvent::ApprovalRequested {
                    request_id,
                    turn_id: state.current_turn(),
                    summary: permission.summary.clone(),
                    details: permission.details.clone(),
                },
            ]
        }
        EventData::Question(question) => {
            let request_id = RequestId::new();
            state.insert_pending(
                request_id,
                PendingRequest::Question {
                    provider_id: question.id.clone(),
                    count: question.answer_count,
                },
            )?;
            vec![
                HarnessEvent::Status {
                    status: SessionStatus::WaitingForApproval,
                },
                HarnessEvent::UserInputRequested {
                    request_id,
                    turn_id: state.current_turn(),
                    prompt: question.prompt.clone(),
                },
            ]
        }
        EventData::Other => vec![opaque(event)],
    };
    for mapped in &output {
        mapped.ensure_valid()?;
    }
    Ok(std::mem::take(&mut output))
}

fn map_status(
    state: &mut MappingState,
    status: &ProviderStatus,
    event: &OpenCodeEvent,
) -> Vec<HarnessEvent> {
    match status {
        ProviderStatus::Busy => vec![HarnessEvent::Status {
            status: SessionStatus::Running,
        }],
        ProviderStatus::Idle => finish_turn(state, true),
        ProviderStatus::Retry { message } => vec![HarnessEvent::Error {
            code: "session_retry".to_owned(),
            message: message.clone(),
            is_retryable: true,
        }],
        ProviderStatus::Other(_) => vec![opaque(event)],
    }
}

fn finish_turn(state: &mut MappingState, is_success: bool) -> Vec<HarnessEvent> {
    let mut events = state.finish_turn().map_or_else(Vec::new, |turn_id| {
        vec![HarnessEvent::TurnCompleted {
            turn_id,
            is_success,
            summary: None,
        }]
    });
    events.push(HarnessEvent::Status {
        status: SessionStatus::Ready,
    });
    events
}

pub(super) fn opaque(event: &OpenCodeEvent) -> HarnessEvent {
    HarnessEvent::Opaque {
        provider_type: event.event_type().to_owned(),
        payload: event.raw().clone(),
    }
}
