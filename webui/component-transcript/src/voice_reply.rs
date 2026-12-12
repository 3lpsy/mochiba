use crate::delta::MessageStore;
use crate::presentation::{Block, blocks, planning_turns};
use dioxus::prelude::*;
use gatehouse_webui_api::UserMessage;
use gatehouse_webui_model::EventTimeline;
use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionId, TurnId};
use mochiba_webui_provider_workbench::{CompletedAssistantReply, VoiceTurnOutcome};
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_REJECTION_REASON: &str = "The harness rejected this message.";

/// Publishes the latest transcript turn outcome for this session into workbench context.
pub(crate) fn use_publish_outcome(
    session: SessionId,
    timeline: Signal<EventTimeline>,
    messages: Signal<MessageStore>,
) {
    let mut outcomes = try_use_context::<Signal<BTreeMap<SessionId, VoiceTurnOutcome>>>();
    use_effect(move || {
        let Some(outcomes) = outcomes.as_mut() else {
            return;
        };
        let events = timeline.read().events().to_vec();
        let inputs = messages.read().ordered();
        let next = latest_outcome(&inputs, &events);
        match next {
            Some(outcome) => {
                if outcomes.peek().get(&session) != Some(&outcome) {
                    outcomes.write().insert(session, outcome);
                }
            }
            None => {
                if outcomes.peek().contains_key(&session) {
                    outcomes.write().remove(&session);
                }
            }
        }
    });
}

/// Computes the latest completed, rejected, or fatal error outcome from transcript state.
pub(crate) fn latest_outcome(
    messages: &[UserMessage],
    events: &[EventEnvelope],
) -> Option<VoiceTurnOutcome> {
    let completed_turns: BTreeSet<TurnId> = events
        .iter()
        .filter_map(|envelope| match envelope.event {
            HarnessEvent::TurnCompleted { turn_id, .. } => Some(turn_id),
            _ => None,
        })
        .collect();

    if let Some(last_msg) = messages.last()
        && last_msg.delivery_status == "rejected"
        && !completed_turns.contains(&last_msg.turn_id)
    {
        let reason = last_msg
            .rejection_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_REJECTION_REASON)
            .to_owned();
        return Some(VoiceTurnOutcome::Rejected {
            turn_id: last_msg.turn_id,
            reason,
        });
    }

    let latest_completed = events
        .iter()
        .rev()
        .find_map(|envelope| match &envelope.event {
            HarnessEvent::TurnCompleted {
                turn_id,
                is_success,
                summary,
            } => Some((*turn_id, envelope.sequence, *is_success, summary.clone())),
            _ => None,
        });

    let completed_seq = latest_completed.as_ref().map_or(0, |(_, seq, _, _)| *seq);
    if let Some((sequence, message)) = events.iter().rev().find_map(|envelope| {
        if envelope.sequence <= completed_seq {
            return None;
        }
        match &envelope.event {
            HarnessEvent::Error {
                code,
                message,
                is_retryable: false,
            } if code != "controls_rejected" => Some((envelope.sequence, message.clone())),
            _ => None,
        }
    }) {
        return Some(VoiceTurnOutcome::Failed { sequence, message });
    }

    let (turn_id, sequence, is_success, summary) = latest_completed?;
    let text = assemble_turn_reply(turn_id, events, summary);
    Some(VoiceTurnOutcome::Completed(CompletedAssistantReply {
        turn_id,
        sequence,
        is_success,
        text,
    }))
}

fn assemble_turn_reply(
    turn_id: TurnId,
    events: &[EventEnvelope],
    summary: Option<String>,
) -> String {
    let is_plan = planning_turns(events).contains(&turn_id);
    let turn_events: Vec<EventEnvelope> = events
        .iter()
        .filter(|envelope| crate::event_turn(&envelope.event) == Some(turn_id))
        .cloned()
        .collect();
    let visible = blocks(&turn_events, is_plan);
    let mut parts = Vec::new();
    let mut recap = summary;
    for block in visible {
        match block {
            Block::Text(text) | Block::Plan(text) => {
                if !text.trim().is_empty() {
                    parts.push(text);
                }
            }
            Block::Event(HarnessEvent::TurnCompleted {
                summary: Some(text),
                ..
            }) if recap.is_none() => {
                recap = Some(text);
            }
            _ => {}
        }
    }
    if !parts.is_empty() {
        return parts.join("\n\n");
    }
    recap
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_default()
}
