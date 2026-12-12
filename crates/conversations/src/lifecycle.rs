use gatehouse_wire::{ActorId, SessionId};
use mochiba_state::{
    Gatehouse, Machine, ServerError,
    service::{change, now},
};
use std::future::Future;

pub trait ConversationLifecycle {
    fn dispatch_lifecycle(
        &self,
        machine_id: &str,
        actor_id: ActorId,
        session_id: SessionId,
        is_suspended: bool,
    ) -> impl Future<Output = Result<u64, ServerError>> + Send;
    fn await_assignment(
        &self,
        machine: &str,
        sequence: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn await_session_ready(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ConversationLifecycle for Gatehouse {
    async fn dispatch_lifecycle(
        &self,
        machine_id: &str,
        actor_id: ActorId,
        session_id: SessionId,
        is_suspended: bool,
    ) -> Result<u64, ServerError> {
        let _guard = self.mutation.lock().await;
        let (doc, mut machine): (_, Machine) = self.document("machines", machine_id).await?;
        if machine.is_revoked || machine.is_draining || machine.expires_at <= now() {
            return Err(ServerError::Unavailable);
        }
        machine.next_assignment = machine
            .next_assignment
            .checked_add(1)
            .ok_or(ServerError::Conflict)?;
        let sequence = machine.next_assignment;
        let message = orch_control::ServerMessage::SessionLifecycle {
            sequence,
            expires_at_unix_seconds: now() + 60,
            actor_id,
            session_id,
            is_suspended,
        };
        self.store
            .apply(vec![
                change("machines", machine_id, Some(doc.revision), &machine)?,
                change(
                    "assignments",
                    &format!("{machine_id}-{sequence:020}"),
                    None,
                    &message,
                )?,
            ])
            .await?;
        self.changed.notify_waiters();
        Ok(sequence)
    }
    async fn await_assignment(&self, machine: &str, sequence: u64) -> Result<(), ServerError> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
        loop {
            if let Some(row) = self
                .store
                .get("assignment_results", &format!("{machine}-{sequence:020}"))
                .await?
            {
                return if row.value == true {
                    Ok(())
                } else {
                    Err(ServerError::Unavailable)
                };
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ServerError::Unavailable);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    async fn await_session_ready(&self, session: SessionId) -> Result<(), ServerError> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(3);
        loop {
            let (_, session): (_, mochiba_state::SessionRecord) =
                self.document("sessions", &session.to_string()).await?;
            if session.status == "ready" {
                return Ok(());
            }
            if !matches!(
                session.status.as_str(),
                "pending" | "starting" | "preparing"
            ) {
                return Err(ServerError::Unavailable);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ServerError::Unavailable);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}
pub(super) async fn discard_child(
    server: &Gatehouse,
    machine_id: &str,
    actor_id: ActorId,
    session_id: SessionId,
) -> Result<(), ServerError> {
    let sequence = {
        let _guard = server.mutation.lock().await;
        let (doc, mut machine): (_, Machine) = server.document("machines", machine_id).await?;
        machine.next_assignment = machine
            .next_assignment
            .checked_add(1)
            .ok_or(ServerError::Conflict)?;
        let message = orch_control::ServerMessage::Command {
            traceparent: gatehouse_trace_context::traceparent(),
            sequence: machine.next_assignment,
            expires_at_unix_seconds: now() + 60,
            envelope: gatehouse_wire::CommandEnvelope {
                actor_id,
                session_id,
                command_id: gatehouse_wire::CommandId::new(),
                command: gatehouse_wire::HarnessCommand::Terminate,
            },
        };
        server
            .store
            .apply(vec![
                change("machines", machine_id, Some(doc.revision), &machine)?,
                change(
                    "assignments",
                    &format!("{machine_id}-{:020}", machine.next_assignment),
                    None,
                    &message,
                )?,
            ])
            .await?;
        server.changed.notify_waiters();
        machine.next_assignment
    };
    server.await_assignment(machine_id, sequence).await
}
