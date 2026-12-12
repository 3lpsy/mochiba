use super::Controls;
use dioxus::prelude::*;
use gatehouse_wire::{HarnessCommand, HarnessEvent, SessionStatus};

pub(super) fn apply(mut state: Controls, event: HarnessEvent) {
    match event {
        HarnessEvent::Ready { capabilities, .. } => {
            state
                .is_steering_supported
                .set(capabilities.is_steering_supported);
            state
                .is_plan_supported
                .set(capabilities.planning_method.is_some());
            state.is_plan.set(false);
        }
        HarnessEvent::PlanModeChanged { enabled } => {
            state.is_plan.set(enabled);
            acknowledge(state, &HarnessCommand::SetPlanMode { enabled });
        }
        HarnessEvent::ModelChanged { .. } if state.harness.peek().as_str() == "codex" => {
            state.is_plan_supported.set(true);
        }
        HarnessEvent::ControlsAvailable {
            model_efforts,
            approval_policies,
        } => {
            state.model_efforts.set(model_efforts);
            state.supported_policies.set(approval_policies);
        }
        HarnessEvent::EffortChanged { effort } => {
            state.effort.set(effort);
            acknowledge(state, &HarnessCommand::SelectEffort { effort });
        }
        HarnessEvent::ApprovalPolicyChanged { policy } => {
            state.policy.set(Some(policy));
            acknowledge(state, &HarnessCommand::SetApprovalPolicy { policy });
        }
        HarnessEvent::Status { status } => state.is_active.set(matches!(
            status,
            SessionStatus::Running | SessionStatus::WaitingForApproval | SessionStatus::Stopping
        )),
        HarnessEvent::TextDelta { turn_id, .. }
        | HarnessEvent::ToolStarted { turn_id, .. }
        | HarnessEvent::ReasoningDelta { turn_id, .. }
        | HarnessEvent::ApprovalRequested {
            turn_id: Some(turn_id),
            ..
        }
        | HarnessEvent::NetworkPromptRequested {
            turn_id: Some(turn_id),
            ..
        } => {
            state.active_turn.set(Some(turn_id));
            state.is_active.set(true);
        }
        HarnessEvent::TurnCompleted { turn_id, .. } => {
            if state.active_turn.peek().is_none_or(|id| id == turn_id) {
                state.active_turn.set(None);
                state.is_active.set(false);
            }
        }
        HarnessEvent::Error { code, message, .. } if code == "controls_rejected" => {
            state.pending.set(None);
            state.error.set(message);
        }
        _ => {}
    }
    if !(state.is_active)() {
        acknowledge(state, &HarnessCommand::Interrupt);
    }
}

fn acknowledge(mut state: Controls, confirmed: &HarnessCommand) {
    if state
        .pending
        .peek()
        .as_ref()
        .is_some_and(|(_, command)| command == confirmed)
    {
        state.pending.set(None);
        state.error.set(String::new());
    }
}
