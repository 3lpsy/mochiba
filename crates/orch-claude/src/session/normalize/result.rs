use gatehouse_wire::{CounterMode, HarnessEvent, TokenCounts, UsageObservation, UsageSource};
use orch_claude_wire::ClaudeResult;

use super::common::{MAX_EVENT_TEXT_BYTES, NormalizeResult, opaque, truncate};
use crate::session::state::SessionState;

pub(super) fn normalize(state: &mut SessionState, result: &ClaudeResult) -> NormalizeResult {
    let Some(turn_id) = state.complete_turn(result.user_message_uuid()) else {
        return NormalizeResult::events(vec![opaque("result", result.raw().clone())]);
    };
    let mut events = Vec::new();
    let usage = result.usage();
    if usage.input_tokens > 0 || usage.output_tokens > 0 {
        events.push(HarnessEvent::Usage {
            turn_id,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        });
    }
    events.push(HarnessEvent::UsageObserved {
        turn_id,
        observation: UsageObservation {
            source: UsageSource::Claude,
            scope_id: turn_id.to_string(),
            epoch: result.session_id().to_owned(),
            mode: CounterMode::Cumulative,
            is_final: true,
            tokens: TokenCounts {
                input: usage.measured_input,
                output: usage.measured_output,
                cache_read: usage.cache_read,
                cache_write: usage.cache_write,
                ..TokenCounts::default()
            },
        },
    });
    let is_success = result.subtype() == "success" && !result.is_error();
    let summary = result
        .result()
        .filter(|summary| !summary.trim().is_empty())
        .map(|summary| truncate(summary.to_owned(), MAX_EVENT_TEXT_BYTES));
    if !is_success {
        let details = result
            .errors()
            .iter()
            .filter(|error| !error.trim().is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("; ");
        let message = if details.is_empty() {
            summary
                .is_none()
                .then(|| "Claude Code could not complete the turn".to_owned())
        } else {
            (summary.as_deref() != Some(details.as_str())).then(|| truncate(details, 16_384))
        };
        if let Some(message) = message {
            events.push(HarnessEvent::Error {
                code: truncate(format!("claude_{}", result.subtype()), 128),
                message,
                is_retryable: false,
            });
        }
    }
    events.push(HarnessEvent::TurnCompleted {
        turn_id,
        is_success,
        summary,
    });
    NormalizeResult::events(events)
}
