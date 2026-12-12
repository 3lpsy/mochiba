use gatehouse_wire::{HarnessEvent, TurnId};
use orch_driver::DriverError;
use serde_json::Value;

use crate::transport::invalid;

pub(crate) fn normalize(
    turn_id: TurnId,
    provider_session: &str,
    update: &Value,
) -> Result<Option<HarnessEvent>, DriverError> {
    let kind = update["sessionUpdate"]
        .as_str()
        .ok_or_else(|| invalid("invalid session update"))?;
    let event = match kind {
        "agent_message_chunk" | "agent_thought_chunk" => {
            if update["content"]["type"] != "text" {
                return Ok(None);
            }
            let text = update["content"]["text"]
                .as_str()
                .ok_or_else(|| invalid("missing ACP text"))?;
            if text.is_empty() {
                return Ok(None);
            }
            if kind == "agent_message_chunk" {
                HarnessEvent::TextDelta {
                    turn_id,
                    text: text.into(),
                }
            } else {
                HarnessEvent::ReasoningDelta {
                    turn_id,
                    text: text.into(),
                }
            }
        }
        "tool_call" => HarnessEvent::ToolStarted {
            turn_id,
            tool_id: field(update, "toolCallId")?,
            name: field(update, "title")?,
            summary: None,
        },
        "tool_call_update" if matches!(update["status"].as_str(), Some("completed" | "failed")) => {
            HarnessEvent::ToolCompleted {
                turn_id,
                tool_id: field(update, "toolCallId")?,
                is_success: update["status"] == "completed",
                output: None,
            }
        }
        "plan" => {
            let entries = update["entries"]
                .as_array()
                .ok_or_else(|| invalid("missing ACP plan"))?;
            if entries.len() > 128 {
                return Err(invalid("too many plan entries"));
            }
            let mut text = String::new();
            for entry in entries {
                let step = entry["content"]
                    .as_str()
                    .ok_or_else(|| invalid("invalid ACP plan entry"))?;
                if step.len() > 4_096 || text.len() + step.len() > 32 * 1024 {
                    return Err(invalid("plan exceeds display limit"));
                }
                text.push_str("- ");
                text.push_str(step);
                text.push('\n');
            }
            if text.is_empty() {
                return Ok(None);
            }
            HarnessEvent::PlanProposed { turn_id, text }
        }
        "usage_update" => {
            let Some(observation) =
                crate::usage::parse_observation(update, turn_id, provider_session, false)?
            else {
                return Ok(None);
            };
            HarnessEvent::UsageObserved {
                turn_id,
                observation,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(event))
}

fn field(update: &Value, key: &str) -> Result<String, DriverError> {
    update[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .map(str::to_owned)
        .ok_or_else(|| invalid("invalid ACP tool metadata"))
}
