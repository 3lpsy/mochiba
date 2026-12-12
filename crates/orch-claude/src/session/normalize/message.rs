use gatehouse_wire::HarnessEvent;
use orch_claude_wire::{ClaudeContentBlock, ClaudeMessage, ClaudeStreamDelta, ClaudeStreamEvent};
use orch_driver::DriverError;
use serde_json::Value;

use super::common::{
    MAX_EVENT_TEXT_BYTES, MAX_SUMMARY_BYTES, NormalizeResult, opaque, render_json, truncate,
};
use crate::session::state::SessionState;

pub(super) fn normalize_assistant(
    state: &mut SessionState,
    message: &ClaudeMessage,
) -> Result<NormalizeResult, DriverError> {
    let Some(turn_id) = state.current_turn() else {
        return Ok(NormalizeResult::events(vec![opaque(
            "assistant",
            message.raw().clone(),
        )]));
    };
    let mut events = Vec::new();
    for block in message.content() {
        match block {
            ClaudeContentBlock::Text(text)
                if !text.is_empty() && !state.is_partial_text_seen(turn_id) =>
            {
                events.push(HarnessEvent::TextDelta {
                    turn_id,
                    text: text.clone(),
                });
            }
            ClaudeContentBlock::Thinking(text)
                if !text.is_empty() && !state.is_partial_reasoning_seen(turn_id) =>
            {
                events.push(HarnessEvent::ReasoningDelta {
                    turn_id,
                    text: text.clone(),
                });
            }
            ClaudeContentBlock::ToolUse { id, name, input }
                if state.mark_tool_started(turn_id, id) =>
            {
                events.push(HarnessEvent::ToolStarted {
                    turn_id,
                    tool_id: id.clone(),
                    name: name.clone(),
                    summary: Some(render_json(input, MAX_SUMMARY_BYTES)?),
                });
            }
            ClaudeContentBlock::Unknown(value) => events.push(opaque(
                format!("assistant/content/{}", block_type(value)),
                value.clone(),
            )),
            ClaudeContentBlock::Text(_)
            | ClaudeContentBlock::Thinking(_)
            | ClaudeContentBlock::ToolUse { .. }
            | ClaudeContentBlock::ToolResult { .. } => {}
        }
    }
    Ok(NormalizeResult::events(events))
}

pub(super) fn normalize_user(
    state: &mut SessionState,
    message: &ClaudeMessage,
) -> Result<NormalizeResult, DriverError> {
    let Some(turn_id) = state.current_turn() else {
        return Ok(NormalizeResult::events(vec![opaque(
            "user",
            message.raw().clone(),
        )]));
    };
    let mut events = Vec::new();
    for block in message.content() {
        match block {
            ClaudeContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => events.push(HarnessEvent::ToolCompleted {
                turn_id,
                tool_id: tool_use_id.clone(),
                is_success: !is_error,
                output: render_tool_output(content)?,
            }),
            ClaudeContentBlock::Unknown(value) => events.push(opaque(
                format!("user/content/{}", block_type(value)),
                value.clone(),
            )),
            ClaudeContentBlock::Text(_)
            | ClaudeContentBlock::Thinking(_)
            | ClaudeContentBlock::ToolUse { .. } => {}
        }
    }
    Ok(NormalizeResult::events(events))
}

pub(super) fn normalize_stream(
    state: &mut SessionState,
    event: &ClaudeStreamEvent,
) -> NormalizeResult {
    let Some(turn_id) = state.current_turn() else {
        return NormalizeResult::events(vec![opaque("stream_event", event.raw().clone())]);
    };
    let normalized = match event.delta() {
        ClaudeStreamDelta::Text(text) if !text.is_empty() => {
            state.mark_partial_text(turn_id);
            HarnessEvent::TextDelta {
                turn_id,
                text: text.clone(),
            }
        }
        ClaudeStreamDelta::Thinking(text) if !text.is_empty() => {
            state.mark_partial_reasoning(turn_id);
            HarnessEvent::ReasoningDelta {
                turn_id,
                text: text.clone(),
            }
        }
        ClaudeStreamDelta::Unknown(_) => opaque("stream_event", event.raw().clone()),
        ClaudeStreamDelta::Text(_) | ClaudeStreamDelta::Thinking(_) => {
            return NormalizeResult::events(Vec::new());
        }
    };
    NormalizeResult::events(vec![normalized])
}

fn render_tool_output(value: &Value) -> Result<Option<String>, DriverError> {
    let output = match value {
        Value::Null => return Ok(None),
        Value::String(text) => truncate(text.clone(), MAX_EVENT_TEXT_BYTES),
        value => render_json(value, MAX_EVENT_TEXT_BYTES)?,
    };
    Ok((!output.is_empty()).then_some(output))
}

fn block_type(value: &Value) -> &str {
    value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
}
