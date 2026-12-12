use gatehouse_wire::{CommandId, HarnessCommand, RequestId, SessionId};
use mochiba_state::{Machine, ServerError, SessionRecord, now};
use orch_control::{AssignmentFailure, Heartbeat, ServerMessage};

pub(super) type ClassifiedAssignment = (
    Option<SessionId>,
    Option<&'static str>,
    Option<(SessionId, CommandId, u64)>,
);

pub(super) fn classify_assignment(
    assignment: ServerMessage,
    sequence: u64,
    is_success: bool,
) -> Result<ClassifiedAssignment, ServerError> {
    match assignment {
        ServerMessage::Start { envelope, .. } => Ok((
            Some(envelope.request.session_id),
            Some(if is_success { "starting" } else { "failed" }),
            None,
        )),
        ServerMessage::Command { envelope, .. } => {
            let chat = matches!(
                envelope.command,
                HarnessCommand::SendMessage { .. }
                    | HarnessCommand::SteerMessage { .. }
                    | HarnessCommand::SendRichMessage { .. }
            )
            .then_some((envelope.session_id, envelope.command_id, sequence));
            let next_status = (matches!(envelope.command, HarnessCommand::Terminate) && is_success)
                .then_some("stopped");
            Ok((Some(envelope.session_id), next_status, chat))
        }
        ServerMessage::Filesystem { .. } => Err(ServerError::Invalid),
        _ => Ok((None, None, None)),
    }
}

pub(super) fn apply_heartbeat(machine: &mut Machine, heartbeat: Heartbeat) {
    machine.last_heartbeat = now();
    machine.capacity = heartbeat.capacity;
    machine.capabilities = heartbeat.capabilities;
    machine.runtime_backend = heartbeat.runtime_backend;
    machine.runtime_report = heartbeat.runtime_report;
    machine.workspace_git_origins = heartbeat.workspace_git_origins;
    machine.is_workspace_git_credentials_available =
        heartbeat.is_workspace_git_credentials_available;
    machine.is_workspace_git_ssh_known_hosts_available =
        heartbeat.is_workspace_git_ssh_known_hosts_available;
    machine.supports_staged_git_workspaces = heartbeat.supports_staged_git_workspaces;
    machine.shared_storage_roots = heartbeat.shared_storage_roots;
    machine.acp_agents = heartbeat.acp_agents;
}

pub(super) fn apply_assignment_status(
    session: &mut SessionRecord,
    status: &str,
    runtime_epoch: Option<RequestId>,
    failure: Option<AssignmentFailure>,
) {
    if matches!(
        session.status.as_str(),
        "reconciliation_required" | "completed" | "failed" | "stopped"
    ) || (status == "starting" && session.status != "pending")
    {
        return;
    }
    session.status = status.into();
    if status == "starting" {
        session.started_runtime_epoch = runtime_epoch;
    }
    if status == "failed" {
        session.failure_reason = Some(
            failure
                .unwrap_or(AssignmentFailure::Failed)
                .message()
                .into(),
        );
    }
}
