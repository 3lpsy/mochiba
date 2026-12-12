use gatehouse_wire::{HarnessEvent, SessionStatus};
use mochiba_state::SessionRecord;

const MAX_PENDING_NETWORK_PROMPTS: usize = 16;

/// Updates session status and pending approval/prompt tracking in O(1) per event.
pub(super) fn apply_observed_event(session: &mut SessionRecord, event: &HarnessEvent) {
    if matches!(session.status.as_str(), "completed" | "failed" | "stopped") {
        clear_pending(session);
        return;
    }
    if let HarnessEvent::Status { status } = event {
        apply_status_event(session, *status);
        return;
    }
    if session.status == "stopping" {
        if let HarnessEvent::NetworkPromptResolved { request_id, .. } = event {
            session.pending_network_prompts.remove(request_id);
        }
        return;
    }
    match event {
        HarnessEvent::NetworkPromptRequested { request_id, .. } => {
            if session.status != "waiting_for_approval" {
                session.pre_approval_status = Some(session.status.clone());
            }
            if session.pending_network_prompts.len() < MAX_PENDING_NETWORK_PROMPTS {
                session.pending_network_prompts.insert(*request_id);
            }
            session.status = "waiting_for_approval".into();
        }
        HarnessEvent::NetworkPromptResolved { request_id, .. } => {
            session.pending_network_prompts.remove(request_id);
            if session.status == "waiting_for_approval"
                && session.pending_network_prompts.is_empty()
                && !session.has_pending_tool_approval
            {
                session.status = session
                    .pre_approval_status
                    .take()
                    .unwrap_or_else(|| "running".into());
            }
        }
        HarnessEvent::ApprovalRequested { .. } => {
            if session.status != "waiting_for_approval" {
                session.pre_approval_status = Some(session.status.clone());
            }
            session.has_pending_tool_approval = true;
            session.status = "waiting_for_approval".into();
        }
        HarnessEvent::TurnCompleted { .. } => {
            session.has_pending_tool_approval = false;
            if session.pending_network_prompts.is_empty() {
                session.pre_approval_status = None;
                session.status = "ready".into();
            } else {
                session.pre_approval_status = Some("ready".into());
                session.status = "waiting_for_approval".into();
            }
        }
        // Buffered output does not prove that a pending approval was resolved.
        _ if session.status == "waiting_for_approval" => {
            if matches!(event, HarnessEvent::Ready { .. }) {
                session.pre_approval_status = Some("ready".into());
            }
        }
        HarnessEvent::Ready { .. } => {
            session.status = "ready".into();
        }
        HarnessEvent::TextDelta { .. }
        | HarnessEvent::ReasoningDelta { .. }
        | HarnessEvent::ToolStarted { .. }
        | HarnessEvent::ToolCompleted { .. } => {
            session.status = "running".into();
        }
        _ => {}
    }
}

fn apply_status_event(session: &mut SessionRecord, status: SessionStatus) {
    match status {
        SessionStatus::Completed => {
            clear_pending(session);
            session.status = "completed".into();
        }
        SessionStatus::Failed => {
            clear_pending(session);
            session.status = "failed".into();
        }
        SessionStatus::Stopping => {
            session.status = "stopping".into();
        }
        SessionStatus::WaitingForApproval => {
            if session.status != "waiting_for_approval" {
                session.pre_approval_status = Some(session.status.clone());
            }
            session.status = "waiting_for_approval".into();
        }
        SessionStatus::Running | SessionStatus::Ready => {
            let target = if status == SessionStatus::Running {
                "running"
            } else {
                "ready"
            };
            session.has_pending_tool_approval = false;
            if session.pending_network_prompts.is_empty() {
                session.pre_approval_status = None;
                session.status = target.into();
            } else {
                session.pre_approval_status = Some(target.into());
                session.status = "waiting_for_approval".into();
            }
        }
        SessionStatus::Starting => {
            session.status = "starting".into();
        }
        SessionStatus::Disconnected => {
            session.status = "disconnected".into();
        }
    }
}

fn clear_pending(session: &mut SessionRecord) {
    session.pending_network_prompts.clear();
    session.has_pending_tool_approval = false;
    session.pre_approval_status = None;
}

#[cfg(test)]
#[path = "status/tests.rs"]
mod tests;
