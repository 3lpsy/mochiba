use super::model::{Record, Run};
use crate::{access::workflow_source, runs::finish_workflow_run};
use gatehouse_store::Document;
use gatehouse_wire::{
    CommandDelivery, CommandEnvelope, CommandId, HarnessCommand, HarnessEvent, TurnId,
};
use mochiba_conversations::{ConversationIdle as _, ConversationRecords as _};
use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::{SessionCommandDelivery as _, SessionEvents as _};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{change, now},
};
use wire_workflows::{StepEvidence, WorkflowStatus, WorkflowTarget};

pub(super) async fn dispatch_workflow_step(
    server: &Gatehouse,
    actor: &Principal,
    workflow: &Document,
    record: Record,
    doc: Document,
    mut run: Run,
) -> Result<(), ServerError> {
    if !run.is_prepared || run.view.status.is_terminal() {
        return Ok(());
    }
    let dest = if record.definition.target == WorkflowTarget::Thread {
        let thread = server
            .conversation(actor, record.definition.source_session)
            .await?;
        if thread.transition.is_some() {
            return Ok(());
        }
        thread.active_session_id
    } else {
        run.view.session
    };
    let target = workflow_source(server, actor, dest).await?;
    if matches!(
        target.status.as_str(),
        "completed" | "failed" | "stopped" | "reconciliation_required"
    ) {
        return Err(ServerError::RuntimeUnavailable);
    }
    let (_, machine): (_, mochiba_state::Machine) =
        server.document("machines", &target.machine_id).await?;
    if machine.connection_id.is_none() || machine.last_heartbeat.saturating_add(60) < now() {
        return Ok(());
    }
    server.ensure_turns_settled(actor, dest).await?;
    let index = run.view.evidence.len();
    let text = run
        .view
        .steps
        .get(index)
        .ok_or(ServerError::Conflict)?
        .clone();
    let turn = TurnId::new();
    let command_id = CommandId::new();
    run.command = Some(command_id);
    run.cursor = target.last_sequence;
    run.view.status = WorkflowStatus::Running;
    run.view.evidence.push(StepEvidence {
        index,
        session: dest,
        turn,
        sent_at: now(),
        finished_at: None,
        success: None,
    });
    let updated = change("workflow_runs", &doc.id, Some(doc.revision), &run)?;
    // The assignment and its evidence commit together, so restart never resends an uncertain step.
    server
        .dispatch_command(
            actor,
            CommandEnvelope {
                actor_id: actor.actor_id,
                session_id: dest,
                command_id,
                command: HarnessCommand::SendMessage {
                    turn_id: turn,
                    text,
                },
            },
            vec![
                updated,
                change("workflows", &workflow.id, Some(workflow.revision), &record)?,
            ],
        )
        .await
}

pub(super) async fn observe_workflow_step(
    server: &Gatehouse,
    actor: &Principal,
    doc: &Document,
    record: Record,
    run_doc: &Document,
    mut run: Run,
    command: CommandId,
) -> Result<(), ServerError> {
    let evidence = run
        .view
        .evidence
        .last_mut()
        .ok_or(ServerError::Unavailable)?;
    let session = evidence.session;
    let destination = workflow_source(server, actor, session).await?;
    let delivery = server.command_delivery(actor, session, command).await?;
    let mut final_result = None;
    if matches!(delivery, CommandDelivery::Rejected { .. }) {
        final_result = Some(false);
    } else {
        let events = server
            .session_events(actor, &session.to_string(), run.cursor)
            .await?;
        for event in events {
            run.cursor = event.sequence;
            if let HarnessEvent::TurnCompleted {
                turn_id,
                is_success,
                ..
            } = event.event
                && turn_id == evidence.turn
            {
                final_result = Some(is_success);
                break;
            }
        }
    }
    if final_result.is_none()
        && matches!(
            destination.status.as_str(),
            "completed" | "failed" | "stopped" | "reconciliation_required"
        )
    {
        final_result = Some(false);
    }
    if let Some(success) = final_result {
        evidence.success = Some(success);
        evidence.finished_at = Some(now());
        run.command = None;
        if !success || run.view.evidence.len() == run.view.steps.len() {
            let (status, detail) = if success {
                (WorkflowStatus::Completed, "All steps completed.")
            } else {
                (
                    WorkflowStatus::Failed,
                    "The worker rejected or failed this step.",
                )
            };
            finish_workflow_run(server, doc, record, run_doc, run, status, detail).await?;
            return Ok(());
        }
    }
    let value = serde_json::to_value(&run).map_err(|_| ServerError::Unavailable)?;
    if value != run_doc.value {
        server
            .save("workflow_runs", &run_doc.id, Some(run_doc.revision), &value)
            .await?;
    }
    Ok(())
}
