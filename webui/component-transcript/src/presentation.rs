use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionStatus};

pub(crate) enum Block {
    Text(String),
    Plan(String),
    Reasoning(String),
    Event(HarnessEvent),
    Tool {
        id: String,
        name: String,
        summary: Option<String>,
        output: Option<String>,
        is_success: Option<bool>,
    },
}
pub(crate) fn planning_turns(
    events: &[EventEnvelope],
) -> std::collections::BTreeSet<gatehouse_wire::TurnId> {
    let mut turns = std::collections::BTreeSet::new();
    let mut is_plan = false;
    for event in events {
        match &event.event {
            HarnessEvent::Ready { .. } => is_plan = false,
            HarnessEvent::PlanModeChanged { enabled } => is_plan = *enabled,
            other if is_plan => {
                if let Some(turn) = crate::event_turn(other) {
                    turns.insert(turn);
                }
            }
            _ => {}
        }
    }
    turns
}

pub(crate) fn blocks(events: &[EventEnvelope], is_plan: bool) -> Vec<Block> {
    let mut result = Vec::new();
    let response: String = events
        .iter()
        .filter_map(|event| match &event.event {
            HarnessEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    for envelope in events {
        match &envelope.event {
            HarnessEvent::TextDelta { text, .. } => {
                if let Some(Block::Text(value)) = result.last_mut() {
                    value.push_str(text);
                } else {
                    result.push(Block::Text(text.clone()));
                }
            }
            HarnessEvent::PlanProposed { text, .. } => {
                if let Some(index) = result.iter().rposition(
                    |block| matches!(block, Block::Text(prior) if prior.trim() == text.trim()),
                ) {
                    result.remove(index);
                }
                result.push(Block::Plan(text.clone()));
            }
            HarnessEvent::ReasoningDelta { text, .. } => {
                if let Some(Block::Reasoning(value)) = result.last_mut() {
                    value.push_str(text);
                } else {
                    result.push(Block::Reasoning(text.clone()));
                }
            }
            HarnessEvent::ToolStarted {
                tool_id,
                name,
                summary,
                ..
            } => {
                result.push(Block::Tool {
                    id: tool_id.clone(),
                    name: name.clone(),
                    summary: summary.clone(),
                    output: None,
                    is_success: None,
                });
            }
            HarnessEvent::ToolCompleted {
                tool_id,
                output,
                is_success,
                ..
            } => {
                if let Some(Block::Tool {
                    output: previous,
                    is_success: status,
                    ..
                }) = result
                    .iter_mut()
                    .rev()
                    .find(|block| matches!(block,Block::Tool{id,..} if id==tool_id))
                {
                    previous.clone_from(output);
                    *status = Some(*is_success);
                } else {
                    result.push(Block::Tool {
                        id: tool_id.clone(),
                        name: tool_id.clone(),
                        summary: None,
                        output: output.clone(),
                        is_success: Some(*is_success),
                    });
                }
            }
            HarnessEvent::TurnCompleted {
                turn_id,
                is_success,
                summary,
            } => {
                result.push(Block::Event(HarnessEvent::TurnCompleted {
                    turn_id: *turn_id,
                    is_success: *is_success,
                    summary: summary
                        .clone()
                        .filter(|text| text.trim() != response.trim()),
                }));
            }
            event => result.push(Block::Event(event.clone())),
        }
    }
    if is_plan {
        mark_completed_plan(&mut result, events);
    }
    result
}

fn mark_completed_plan(result: &mut Vec<Block>, events: &[EventEnvelope]) {
    if !result.iter().any(|b| matches!(b, Block::Plan(_)))
        && events.iter().any(|e| {
            matches!(
                e.event,
                HarnessEvent::TurnCompleted {
                    is_success: true,
                    ..
                }
            )
        })
    {
        if let Some(block) = result
            .iter_mut()
            .rev()
            .find(|b| matches!(b, Block::Text(_)))
        {
            if let Block::Text(text) = block {
                *block = Block::Plan(std::mem::take(text));
            }
        } else if let Some(Block::Event(HarnessEvent::TurnCompleted { summary, .. })) =
            result.last_mut()
            && let Some(text) = summary.take()
        {
            result.insert(result.len() - 1, Block::Plan(text));
        }
    }
}
pub(crate) fn current_status(events: &[EventEnvelope]) -> Option<&'static str> {
    let has_pending_network_prompt = events.iter().any(|envelope| {
        let HarnessEvent::NetworkPromptRequested { request_id, .. } = &envelope.event else {
            return false;
        };
        !events.iter().any(|later| {
            later.sequence > envelope.sequence
                && match &later.event {
                    HarnessEvent::NetworkPromptResolved {
                        request_id: resolved,
                        ..
                    } => resolved == request_id,
                    HarnessEvent::Status {
                        status: SessionStatus::Completed | SessionStatus::Failed,
                    } => true,
                    _ => false,
                }
        })
    });
    if has_pending_network_prompt {
        return Some("Waiting for approval");
    }
    events.iter().rev().find_map(|event| match &event.event {
        HarnessEvent::Ready { .. } => Some("Ready"),
        HarnessEvent::TurnCompleted { is_success, .. } => Some(if *is_success {
            "Ready"
        } else {
            "Last turn failed"
        }),
        HarnessEvent::Status { status } => Some(match status {
            SessionStatus::Starting => "Starting",
            SessionStatus::Ready => "Ready",
            SessionStatus::Running => "Running",
            SessionStatus::WaitingForApproval => "Waiting for approval",
            SessionStatus::Stopping => "Stopping",
            SessionStatus::Completed => "Session ended",
            SessionStatus::Failed => "Session failed",
            SessionStatus::Disconnected => "Disconnected",
        }),
        _ => None,
    })
}
