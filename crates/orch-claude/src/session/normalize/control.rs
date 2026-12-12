use gatehouse_wire::{HarnessEvent, SessionStatus};
use orch_claude_wire::{ClaudeControlRequest, ClaudeInput, ClaudePermissionRequest};
use orch_driver::DriverError;

use super::common::{MAX_SUMMARY_BYTES, NormalizeResult, opaque, truncate, wire_error};
use crate::session::state::{PendingApproval, PendingInsert, SessionState};

pub(super) fn normalize(
    state: &mut SessionState,
    request: &ClaudeControlRequest,
) -> Result<NormalizeResult, DriverError> {
    match request {
        ClaudeControlRequest::Permission(request) => normalize_permission(state, request),
        ClaudeControlRequest::UserDialog {
            request_id,
            dialog_kind,
            raw,
        } => {
            let response =
                ClaudeInput::cancel_dialog(request_id).map_err(|error| wire_error(&error))?;
            Ok(NormalizeResult::response(
                vec![opaque(
                    format!("control_request/{dialog_kind}"),
                    raw.clone(),
                )],
                response,
            ))
        }
        ClaudeControlRequest::Unknown {
            request_id,
            subtype,
            raw,
        } => {
            let response =
                ClaudeInput::reject_control(request_id).map_err(|error| wire_error(&error))?;
            Ok(NormalizeResult::response(
                vec![opaque(format!("control_request/{subtype}"), raw.clone())],
                response,
            ))
        }
    }
}

fn normalize_permission(
    state: &mut SessionState,
    request: &ClaudePermissionRequest,
) -> Result<NormalizeResult, DriverError> {
    if state.is_plan && request.tool_name() == "ExitPlanMode" {
        let response = ClaudeInput::deny_permission(
            request.request_id(),
            request.tool_use_id(),
            "The user can leave plan mode in the composer. End this turn with your proposed plan.",
        )
        .map_err(|err| wire_error(&err))?;
        let events = state
            .current_turn()
            .zip(request.input()["plan"].as_str())
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(turn_id, text)| HarnessEvent::PlanProposed {
                turn_id,
                text: truncate(text.into(), super::common::MAX_EVENT_TEXT_BYTES),
            })
            .into_iter()
            .collect();
        return Ok(NormalizeResult::response(events, response));
    }
    if request.is_user_interaction_required() {
        return deny_unsupported(request, "permission requires Claude-native interaction");
    }
    let approval = PendingApproval {
        provider_request_id: request.request_id().to_owned(),
        tool_use_id: request.tool_use_id().to_owned(),
        input: request.input().clone(),
    };
    match state.insert_approval(approval) {
        PendingInsert::Duplicate => Ok(NormalizeResult::events(Vec::new())),
        PendingInsert::Full => {
            deny_unsupported(request, "too many permission requests are pending")
        }
        PendingInsert::Added(request_id) => {
            let summary = permission_summary(request);
            Ok(NormalizeResult::events(vec![
                HarnessEvent::Status {
                    status: SessionStatus::WaitingForApproval,
                },
                HarnessEvent::ApprovalRequested {
                    request_id,
                    turn_id: state.current_turn(),
                    summary,
                    details: request.raw().clone(),
                },
            ]))
        }
    }
}

fn deny_unsupported(
    request: &ClaudePermissionRequest,
    reason: &str,
) -> Result<NormalizeResult, DriverError> {
    let response =
        ClaudeInput::deny_permission(request.request_id(), request.tool_use_id(), reason)
            .map_err(|error| wire_error(&error))?;
    Ok(NormalizeResult::response(
        vec![HarnessEvent::Error {
            code: "claude_permission_denied".to_owned(),
            message: reason.to_owned(),
            is_retryable: false,
        }],
        response,
    ))
}

fn permission_summary(request: &ClaudePermissionRequest) -> String {
    let summary = request
        .title()
        .or_else(|| request.description())
        .or_else(|| request.display_name())
        .map_or_else(
            || format!("Claude requests permission to use {}", request.tool_name()),
            ToOwned::to_owned,
        );
    truncate(summary, MAX_SUMMARY_BYTES)
}
