use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand};
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord,
    service::{change, now},
};
pub(crate) async fn dispatch_end_child(
    server: &Gatehouse,
    session: &SessionRecord,
) -> Result<u64, ServerError> {
    gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionEnd)
        .with_session(&session.id.to_string())
        .run_result(dispatch_end_traced(server, session))
        .await
}

async fn dispatch_end_traced(
    server: &Gatehouse,
    session: &SessionRecord,
) -> Result<u64, ServerError> {
    let _guard = server.mutation.lock().await;
    let key = session.id.to_string();
    let previous = server.store.get("session_end_assignments", &key).await?;
    if let Some(row) = &previous {
        let sequence: u64 =
            serde_json::from_value(row.value.clone()).map_err(|_| ServerError::Unavailable)?;
        let result = server
            .store
            .get(
                "assignment_results",
                &format!("{}-{sequence:020}", session.machine_id),
            )
            .await?;
        if result.as_ref().is_none_or(|row| row.value == true) {
            return Ok(sequence);
        }
    }
    let (doc, mut machine): (_, Machine) = server.document("machines", &session.machine_id).await?;
    if machine.is_revoked || machine.expires_at <= now() || machine.connection_id.is_none() {
        return Err(ServerError::Unavailable);
    }
    machine.next_assignment = machine
        .next_assignment
        .checked_add(1)
        .ok_or(ServerError::Conflict)?;
    let sequence = machine.next_assignment;
    let assignment = orch_control::ServerMessage::Command {
        traceparent: gatehouse_trace_context::traceparent(),
        sequence,
        expires_at_unix_seconds: now() + 90,
        envelope: CommandEnvelope {
            actor_id: session.owner_id,
            session_id: session.id,
            command_id: CommandId::new(),
            command: HarnessCommand::Terminate,
        },
    };
    server
        .store
        .apply(vec![
            change("machines", &machine.id, Some(doc.revision), &machine)?,
            change(
                "assignments",
                &format!("{}-{sequence:020}", machine.id),
                None,
                &assignment,
            )?,
            change(
                "session_end_assignments",
                &key,
                previous.map(|row| row.revision),
                &sequence,
            )?,
        ])
        .await?;
    server.changed.notify_waiters();
    Ok(sequence)
}
