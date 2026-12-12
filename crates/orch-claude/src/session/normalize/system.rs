use gatehouse_wire::{HarnessEvent, SessionStatus};
use orch_claude_wire::ClaudeSystemEvent;
use serde_json::Value;

use super::common::{NormalizeResult, opaque, truncate};

pub(super) fn normalize(event: &ClaudeSystemEvent) -> NormalizeResult {
    let normalized = match event.subtype() {
        "session_state_changed" => normalize_session_state(event),
        "status" => normalize_status(event),
        "permission_denied" => Some(permission_denied(event)),
        "api_retry" => Some(api_retry(event)),
        _ => None,
    };
    NormalizeResult::events(vec![normalized.unwrap_or_else(|| {
        opaque(format!("system/{}", event.subtype()), event.raw().clone())
    })])
}

fn normalize_session_state(event: &ClaudeSystemEvent) -> Option<HarnessEvent> {
    let status = match event.raw().get("state").and_then(Value::as_str)? {
        "idle" => SessionStatus::Ready,
        "running" => SessionStatus::Running,
        "requires_action" => SessionStatus::WaitingForApproval,
        _ => return None,
    };
    Some(HarnessEvent::Status { status })
}

fn normalize_status(event: &ClaudeSystemEvent) -> Option<HarnessEvent> {
    let status = match event.raw().get("status")? {
        Value::Null => SessionStatus::Ready,
        Value::String(value) if value == "requesting" || value == "compacting" => {
            SessionStatus::Running
        }
        _ => return None,
    };
    Some(HarnessEvent::Status { status })
}

fn permission_denied(event: &ClaudeSystemEvent) -> HarnessEvent {
    let message = event
        .raw()
        .get("message")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map_or_else(
            || "Claude Code denied a tool request".to_owned(),
            |message| truncate(message.to_owned(), 16_384),
        );
    HarnessEvent::Error {
        code: "claude_permission_denied".to_owned(),
        message,
        is_retryable: false,
    }
}

fn api_retry(event: &ClaudeSystemEvent) -> HarnessEvent {
    let message = event
        .raw()
        .get("error")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map_or_else(
            || "Claude Code is retrying a provider request".to_owned(),
            |message| truncate(format!("Claude Code is retrying: {message}"), 16_384),
        );
    HarnessEvent::Error {
        code: "claude_api_retry".to_owned(),
        message,
        is_retryable: true,
    }
}
