use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionId, TurnId};
use mochiba_sessions::{SessionEvents as _, SessionMessages as _, UserMessage};
use mochiba_state::{Gatehouse, Principal, ServerError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Row = (String, String, String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub sequence: u64,
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedTranscript {
    pub entries: Vec<TranscriptEntry>,
    pub next_sequence: u64,
    pub truncated: bool,
}

/// Reads a bounded, paginated transcript slice starting after `after_sequence` (1-based index).
pub async fn read_bounded_transcript(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    after_sequence: u64,
    limit: usize,
    include_tools: bool,
    max_bytes: usize,
) -> Result<BoundedTranscript, ServerError> {
    let limit = limit.clamp(1, 200);
    let max_bytes = max_bytes.clamp(1_024, 65_536);
    let target_entries = usize::try_from(after_sequence)
        .unwrap_or(usize::MAX)
        .saturating_add(limit);
    let max_events = target_entries.saturating_mul(20).clamp(500, 10_000);
    let max_messages = target_entries.saturating_mul(2).clamp(64, 2_000);
    let mut events = Vec::new();
    let mut event_cursor = 0_u64;
    loop {
        let page = server
            .session_events(actor, &session_id.to_string(), event_cursor)
            .await?;
        if page.is_empty() {
            break;
        }
        event_cursor = page.last().map_or(event_cursor, |event| event.sequence);
        events.extend(page);
        if events.len() >= max_events {
            break;
        }
    }
    let mut messages = Vec::new();
    let mut msg_cursor = None;
    loop {
        let page = server
            .session_messages(actor, session_id, msg_cursor)
            .await?;
        messages.extend(page.items);
        if messages.len() >= max_messages {
            break;
        }
        let Some(next) = page.next else {
            break;
        };
        msg_cursor = Some(next);
    }
    let projected = project(&messages, &events)?;
    let mut entries = Vec::new();
    let mut bytes = 0_usize;
    let mut next_sequence = after_sequence;
    let mut truncated = false;
    let mut index = 0_u64;
    for (_, role, text) in projected {
        if !include_tools && role == "tool" {
            continue;
        }
        index = index.saturating_add(1);
        if index <= after_sequence {
            continue;
        }
        if entries.len() >= limit || bytes.saturating_add(text.len()) > max_bytes {
            truncated = true;
            break;
        }
        bytes = bytes.saturating_add(text.len());
        next_sequence = index;
        entries.push(TranscriptEntry {
            sequence: index,
            role,
            text,
        });
    }
    Ok(BoundedTranscript {
        entries,
        next_sequence,
        truncated,
    })
}

pub(super) fn project(
    messages: &[UserMessage],
    events: &[EventEnvelope],
) -> Result<Vec<Row>, ServerError> {
    let mut turns: BTreeMap<TurnId, Vec<&EventEnvelope>> = BTreeMap::new();
    for event in events {
        if let Some(turn) = event_turn(&event.event) {
            turns.entry(turn).or_default().push(event);
        }
    }
    let mut rows = Vec::new();
    let last_input: BTreeMap<_, _> = messages.iter().map(|m| (m.turn_id, m.sequence)).collect();
    for message in messages {
        rows.push((
            format!("message-{}", message.sequence),
            "user".into(),
            format!(
                "{}\n[delivery: {}; image references: {}]",
                message.text,
                message.delivery_status,
                serde_json::to_string(&message.images).map_err(|_| ServerError::Unavailable)?
            ),
        ));
        if last_input.get(&message.turn_id) == Some(&message.sequence)
            && let Some(events) = turns.remove(&message.turn_id)
        {
            append_events(&mut rows, &events);
        }
    }
    let mut remaining = turns.into_values().flatten().collect::<Vec<_>>();
    remaining.sort_by_key(|event| event.sequence);
    append_events(&mut rows, &remaining);
    Ok(rows)
}

fn append_events(rows: &mut Vec<Row>, events: &[&EventEnvelope]) {
    let mut previous_turn = None;
    for event in events {
        let Some((role, text)) = event_text(event) else {
            continue;
        };
        let turn = event_turn(&event.event);
        if matches!(role, "assistant" | "reasoning_summary")
            && previous_turn == turn
            && let Some((previous_source, previous_role, previous_text)) = rows.last_mut()
            && previous_role == role
            && previous_text.len() + text.len() <= 48 * 1024
        {
            *previous_source = format!("event-{}", event.sequence);
            previous_text.push_str(&text);
        } else {
            rows.push((format!("event-{}", event.sequence), role.into(), text));
        }
        previous_turn = turn;
    }
}

pub(super) fn event_turn(event: &HarnessEvent) -> Option<TurnId> {
    match event {
        HarnessEvent::PlanProposed { turn_id, .. }
        | HarnessEvent::TextDelta { turn_id, .. }
        | HarnessEvent::ReasoningDelta { turn_id, .. }
        | HarnessEvent::ToolStarted { turn_id, .. }
        | HarnessEvent::ToolCompleted { turn_id, .. }
        | HarnessEvent::TurnCompleted { turn_id, .. } => Some(*turn_id),
        _ => None,
    }
}

fn event_text(event: &EventEnvelope) -> Option<(&'static str, String)> {
    match &event.event {
        HarnessEvent::PlanProposed { text, .. } => Some(("proposed_plan", text.clone())),
        HarnessEvent::TextDelta { text, .. } => Some(("assistant", text.clone())),
        HarnessEvent::ReasoningDelta { text, .. } => Some(("reasoning_summary", text.clone())),
        HarnessEvent::ToolStarted { name, summary, .. } => Some((
            "tool",
            format!("{name}: {}", summary.as_deref().unwrap_or("started")),
        )),
        HarnessEvent::ToolCompleted {
            is_success, output, ..
        } => Some((
            "tool",
            format!("success={is_success}: {}", output.as_deref().unwrap_or("")),
        )),
        HarnessEvent::TurnCompleted {
            summary: Some(summary),
            ..
        } => Some(("turn_summary", summary.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::CommandId;

    #[test]
    fn project_coalesces_deltas_with_last_sequence_and_preserves_divergent_message_sequences() {
        let turn1 = TurnId::new();
        let turn2 = TurnId::new();
        let session = SessionId::new();
        let messages = vec![
            UserMessage {
                sequence: 500,
                command_id: CommandId::new(),
                turn_id: turn1,
                text: "first prompt".into(),
                delivery_status: "delivered".into(),
                rejection_reason: None,
                submitted_at_unix_ms: 1_000,
                images: Vec::new(),
                attachments: Vec::new(),
            },
            UserMessage {
                sequence: 505,
                command_id: CommandId::new(),
                turn_id: turn2,
                text: "second prompt".into(),
                delivery_status: "delivered".into(),
                rejection_reason: None,
                submitted_at_unix_ms: 2_000,
                images: Vec::new(),
                attachments: Vec::new(),
            },
        ];
        let events = vec![
            EventEnvelope {
                session_id: session,
                sequence: 1,
                emitted_at_unix_ms: 1_100,
                event: HarnessEvent::TextDelta {
                    turn_id: turn1,
                    text: "hello ".into(),
                },
            },
            EventEnvelope {
                session_id: session,
                sequence: 2,
                emitted_at_unix_ms: 1_200,
                event: HarnessEvent::TextDelta {
                    turn_id: turn1,
                    text: "world".into(),
                },
            },
            EventEnvelope {
                session_id: session,
                sequence: 3,
                emitted_at_unix_ms: 2_100,
                event: HarnessEvent::TextDelta {
                    turn_id: turn2,
                    text: "second reply".into(),
                },
            },
        ];
        let rows = project(&messages, &events).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].1, "user");
        assert!(rows[0].2.starts_with("first prompt"));
        // Coalesced TextDelta row must carry the last included event sequence ("event-2").
        assert_eq!(rows[1].0, "event-2");
        assert_eq!(rows[1].1, "assistant");
        assert_eq!(rows[1].2, "hello world");
        assert_eq!(rows[2].1, "user");
        assert!(rows[2].2.starts_with("second prompt"));
        assert_eq!(rows[3].0, "event-3");
        assert_eq!(rows[3].2, "second reply");
    }
}
