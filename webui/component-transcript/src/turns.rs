use crate::event_turn;
use gatehouse_webui_api::UserMessage;
use gatehouse_wire::{EventEnvelope, TurnId};
use std::collections::BTreeMap;

#[derive(Clone, PartialEq)]
pub(crate) struct Turn {
    pub id: TurnId,
    pub inputs: Vec<UserMessage>,
    pub events: Vec<EventEnvelope>,
}

pub(crate) fn group(
    inputs: Vec<UserMessage>,
    events: Vec<EventEnvelope>,
) -> (Vec<Turn>, Vec<EventEnvelope>) {
    let mut turns = Vec::new();
    let mut indices = BTreeMap::new();
    for input in inputs {
        let index = indices.entry(input.turn_id).or_insert_with(|| {
            let index = turns.len();
            turns.push(Turn {
                id: input.turn_id,
                inputs: Vec::new(),
                events: Vec::new(),
            });
            index
        });
        turns[*index].inputs.push(input);
    }
    let mut ungrouped = Vec::new();
    for event in events {
        if let Some(index) = event_turn(&event.event).and_then(|id| indices.get(&id)) {
            turns[*index].events.push(event);
        } else {
            ungrouped.push(event);
        }
    }
    (turns, ungrouped)
}

#[cfg(test)]
mod tests {
    use super::group;
    use gatehouse_webui_api::UserMessage;
    use gatehouse_wire::{CommandId, EventEnvelope, HarnessEvent, SessionId, TurnId};

    #[test]
    fn steering_displays_one_reply_for_both_inputs() {
        let id = TurnId::new();
        let inputs = ["Compare both files", "Only show additions"]
            .into_iter()
            .enumerate()
            .map(|(index, text)| UserMessage {
                sequence: index as u64 + 1,
                command_id: CommandId::new(),
                turn_id: id,
                text: text.into(),
                images: Vec::new(),
                attachments: Vec::new(),
                submitted_at_unix_ms: 0,
                delivery_status: "accepted".into(),
                rejection_reason: None,
            })
            .collect();
        let reply = EventEnvelope {
            session_id: SessionId::new(),
            sequence: 1,
            emitted_at_unix_ms: 1,
            event: HarnessEvent::TextDelta {
                turn_id: id,
                text: "Two additions".into(),
            },
        };
        let (turns, ungrouped) = group(inputs, vec![reply]);
        assert_eq!(ungrouped, []);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].inputs.len(), 2);
        assert_eq!(turns[0].events.len(), 1);
    }
}
