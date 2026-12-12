use gatehouse_wire::{CounterMode, HarnessEvent, TokenCounts, UsageObservation, UsageSource};
use orch_opencode_wire::{OpenCodeEvent, ProviderPart, ProviderToolStatus};

use super::event::opaque;
use crate::session::state::{MappingState, PartKind};

pub(super) fn map_delta(
    state: &MappingState,
    delta: &orch_opencode_wire::PartDelta,
    event: &OpenCodeEvent,
) -> Vec<HarnessEvent> {
    let Some(turn_id) = state.current_turn() else {
        return vec![opaque(event)];
    };
    if delta.field != "text" {
        return vec![opaque(event)];
    }
    match state.part_kind(&delta.part_id) {
        Some(PartKind::Text) => vec![HarnessEvent::TextDelta {
            turn_id,
            text: delta.delta.clone(),
        }],
        Some(PartKind::Reasoning) => vec![HarnessEvent::ReasoningDelta {
            turn_id,
            text: delta.delta.clone(),
        }],
        None => vec![opaque(event)],
    }
}

pub(super) fn map_part(
    state: &mut MappingState,
    part: &ProviderPart,
    event: &OpenCodeEvent,
) -> Vec<HarnessEvent> {
    match part {
        ProviderPart::Text { id } => {
            if state.remember_part(id.clone(), PartKind::Text).is_err() {
                return vec![opaque(event)];
            }
            Vec::new()
        }
        ProviderPart::Reasoning { id } => {
            if state
                .remember_part(id.clone(), PartKind::Reasoning)
                .is_err()
            {
                return vec![opaque(event)];
            }
            Vec::new()
        }
        ProviderPart::Tool {
            call_id,
            name,
            status,
            ..
        } => map_tool(state, call_id, name, status, event),
        ProviderPart::StepFinish {
            id,
            input_tokens,
            output_tokens,
            cache_read,
            cache_write,
            reasoning,
        } => state.current_turn().map_or_else(
            || vec![opaque(event)],
            |turn_id| {
                vec![
                    HarnessEvent::Usage {
                        turn_id,
                        input_tokens: *input_tokens,
                        output_tokens: *output_tokens,
                    },
                    HarnessEvent::UsageObserved {
                        turn_id,
                        observation: UsageObservation {
                            source: UsageSource::OpenCode,
                            scope_id: id.clone(),
                            epoch: turn_id.to_string(),
                            mode: CounterMode::Cumulative,
                            is_final: true,
                            tokens: TokenCounts {
                                input: Some(*input_tokens),
                                output: Some(*output_tokens),
                                cache_read: *cache_read,
                                cache_write: *cache_write,
                                reasoning: *reasoning,
                                is_reasoning_included_in_output: false,
                                ..TokenCounts::default()
                            },
                        },
                    },
                ]
            },
        ),
        ProviderPart::Other { .. } => vec![opaque(event)],
    }
}

fn map_tool(
    state: &mut MappingState,
    tool_id: &str,
    name: &str,
    status: &ProviderToolStatus,
    event: &OpenCodeEvent,
) -> Vec<HarnessEvent> {
    let Some(turn_id) = state.current_turn() else {
        return vec![opaque(event)];
    };
    let mut output = Vec::new();
    let title = match status {
        ProviderToolStatus::Pending { title } | ProviderToolStatus::Running { title } => {
            title.clone()
        }
        ProviderToolStatus::Completed { title, .. } => Some(title.clone()),
        ProviderToolStatus::Error { .. } | ProviderToolStatus::Other(_) => None,
    };
    if !matches!(status, ProviderToolStatus::Other(_)) && state.start_tool(tool_id) {
        output.push(HarnessEvent::ToolStarted {
            turn_id,
            tool_id: tool_id.to_owned(),
            name: name.to_owned(),
            summary: title,
        });
    }
    match status {
        ProviderToolStatus::Completed { output: value, .. } if state.complete_tool(tool_id) => {
            output.push(HarnessEvent::ToolCompleted {
                turn_id,
                tool_id: tool_id.to_owned(),
                is_success: true,
                output: (!value.is_empty()).then(|| value.clone()),
            });
        }
        ProviderToolStatus::Error { error } if state.complete_tool(tool_id) => {
            output.push(HarnessEvent::ToolCompleted {
                turn_id,
                tool_id: tool_id.to_owned(),
                is_success: false,
                output: Some(error.clone()),
            });
        }
        ProviderToolStatus::Other(_) => output.push(opaque(event)),
        _ => {}
    }
    output
}
