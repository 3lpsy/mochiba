use gatehouse_wire::HarnessEvent;
use orch_codex_wire::{ItemLifecycle, MAX_TEXT_BYTES};
use orch_driver::DriverError;
use serde_json::Value;

use crate::session::CodexSession;
use crate::version::harness;

impl CodexSession {
    pub(super) async fn item_event(
        &self,
        lifecycle: ItemLifecycle,
        is_completed: bool,
    ) -> Result<HarnessEvent, DriverError> {
        self.ensure_thread(&lifecycle.thread_id)?;
        let turn_id = self
            .state
            .lock()
            .await
            .correlate_turn(&lifecycle.provider_turn_id)?;
        let item_type = text(&lifecycle.item, "type", 200)?;
        let tool_id = text(&lifecycle.item, "id", 512)?.to_owned();
        if is_completed && item_type == "plan" {
            return Ok(HarnessEvent::PlanProposed {
                turn_id,
                text: text(&lifecycle.item, "text", MAX_TEXT_BYTES)?.into(),
            });
        }
        if !is_tool(item_type) {
            return Ok(HarnessEvent::Opaque {
                provider_type: format!(
                    "item/{}:{item_type}",
                    if is_completed { "completed" } else { "started" }
                ),
                payload: lifecycle.item,
            });
        }
        if is_completed {
            Ok(HarnessEvent::ToolCompleted {
                turn_id,
                tool_id,
                is_success: is_successful(&lifecycle.item),
                output: output(&lifecycle.item),
            })
        } else {
            Ok(HarnessEvent::ToolStarted {
                turn_id,
                tool_id,
                name: tool_name(&lifecycle.item, item_type),
                summary: summary(&lifecycle.item, item_type),
            })
        }
    }
}

fn is_tool(item_type: &str) -> bool {
    matches!(
        item_type,
        "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "dynamicToolCall"
            | "webSearch"
            | "imageView"
            | "collabAgentToolCall"
            | "subAgentActivity"
    )
}

fn tool_name(item: &Value, item_type: &str) -> String {
    let name = match item_type {
        "collabAgentToolCall" | "subAgentActivity" => format!(
            "Agent · {}",
            item.get("tool")
                .or_else(|| item.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("activity")
        ),
        "mcpToolCall" => format!(
            "mcp:{}/{}",
            item.get("server")
                .and_then(Value::as_str)
                .unwrap_or("unknown"),
            item.get("tool")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ),
        "dynamicToolCall" => item
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("dynamic_tool")
            .to_owned(),
        other => other.to_owned(),
    };
    if is_bounded_text(&name, 512) {
        name
    } else {
        item_type.to_owned()
    }
}

fn summary(item: &Value, item_type: &str) -> Option<String> {
    let summary = match item_type {
        "commandExecution" => item.get("command").and_then(Value::as_str),
        "webSearch" => item.get("query").and_then(Value::as_str),
        "imageView" => item.get("path").and_then(Value::as_str),
        "collabAgentToolCall" => item.get("prompt").and_then(Value::as_str),
        "subAgentActivity" => item.get("agentPath").and_then(Value::as_str),
        _ => None,
    }?;
    is_bounded_text(summary, 16_384).then(|| summary.to_owned())
}

fn is_successful(item: &Value) -> bool {
    if item.get("type").and_then(Value::as_str) == Some("subAgentActivity") {
        return true;
    }
    item.get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "completed" | "success"))
}

fn output(item: &Value) -> Option<String> {
    let direct = item
        .get("aggregatedOutput")
        .or_else(|| item.get("result"))
        .or_else(|| item.get("agentsStates"))
        .or_else(|| item.get("error"));
    let output = match direct {
        Some(Value::String(text)) => text.clone(),
        Some(value) if !value.is_null() => serde_json::to_string(value).ok()?,
        _ if item.get("type").and_then(Value::as_str) == Some("fileChange") => {
            serde_json::to_string(item.get("changes")?).ok()?
        }
        _ => return None,
    };
    is_bounded_text(&output, MAX_TEXT_BYTES).then_some(output)
}

fn text<'a>(item: &'a Value, field: &'static str, maximum: usize) -> Result<&'a str, DriverError> {
    let value = item
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| DriverError::protocol(harness(), format!("item {field} is missing")))?;
    if is_bounded_text(value, maximum) {
        Ok(value)
    } else {
        Err(DriverError::protocol(
            harness(),
            format!("item {field} is invalid"),
        ))
    }
}

fn is_bounded_text(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty() && value.len() <= maximum && !value.contains('\0')
}
