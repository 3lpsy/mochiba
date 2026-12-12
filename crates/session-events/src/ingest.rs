use gatehouse_wire::{EnsureValid, EventEnvelope, HarnessEvent};
use mochiba_agent_tools_store::AgentToolTokens as _;
use mochiba_conversations::{ConversationCheckpointsRecords as _, ConversationControlGuard as _};
use mochiba_delegations::DelegationRecords as _;
use mochiba_guards::MachineAccess as _;
use mochiba_notification_delivery::NotificationWorker as _;
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord,
    service::change,
    streams::{CatalogSignal, SessionSignal},
};
use mochiba_workspaces::WorkspaceGit as _;
use std::future::Future;

pub trait SessionIngest {
    fn ingest(
        &self,
        machine_id: &str,
        connection: gatehouse_wire::RequestId,
        sequence: u64,
        envelope: EventEnvelope,
    ) -> impl Future<Output = Result<u64, ServerError>> + Send;
    fn ingest_checkpoint(
        &self,
        machine_id: &str,
        connection: gatehouse_wire::RequestId,
        sequence: u64,
        envelope: EventEnvelope,
        workspace: Option<mochiba_checkpoint::PackedWorkspace>,
    ) -> impl Future<Output = Result<u64, ServerError>> + Send;
}

impl SessionIngest for Gatehouse {
    async fn ingest(
        &self,
        machine_id: &str,
        connection: gatehouse_wire::RequestId,
        sequence: u64,
        envelope: EventEnvelope,
    ) -> Result<u64, ServerError> {
        self.ingest_checkpoint(machine_id, connection, sequence, envelope, None)
            .await
    }
    #[allow(clippy::too_many_lines)]
    async fn ingest_checkpoint(
        &self,
        machine_id: &str,
        connection: gatehouse_wire::RequestId,
        sequence: u64,
        envelope: EventEnvelope,
        workspace: Option<mochiba_checkpoint::PackedWorkspace>,
    ) -> Result<u64, ServerError> {
        envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let guard = self.mutation.lock().await;
        let (machine_doc, mut machine): (_, Machine) =
            self.document("machines", machine_id).await?;
        self.ensure_connection(&machine, connection).await?;
        if sequence == 0 {
            return Err(ServerError::Invalid);
        }
        let transport_id = format!("{machine_id}-{sequence:020}");
        let fingerprint = workspace
            .as_ref()
            .map(|blob| mochiba_state::service::digest(blob.encoded_bytes()));
        if sequence <= machine.received_events {
            let (_, existing): (_, EventEnvelope) =
                self.document("received_events", &transport_id).await?;
            let prior = self
                .store
                .get("received_checkpoint_files", &transport_id)
                .await?;
            return if existing == envelope
                && prior.as_ref().and_then(|doc| doc.value.as_str()) == fingerprint.as_deref()
            {
                Ok(machine.received_events)
            } else {
                Err(ServerError::Conflict)
            };
        }
        if Some(sequence) != machine.received_events.checked_add(1) {
            return Err(ServerError::Conflict);
        }
        let (session_doc, mut session): (_, SessionRecord) = self
            .document("sessions", &envelope.session_id.to_string())
            .await?;
        if session.machine_id != machine_id {
            return Err(ServerError::Forbidden);
        }
        if session.status == "reconciliation_required" {
            return Err(ServerError::Conflict);
        }
        let expected_worker_seq = session
            .last_worker_sequence
            .unwrap_or(session.last_sequence)
            .checked_add(1);
        if Some(envelope.sequence) != expected_worker_seq {
            return Err(ServerError::Conflict);
        }
        let stored_sequence = session
            .last_sequence
            .checked_add(1)
            .ok_or(ServerError::Conflict)?;
        let prev_status = session.status.clone();
        let prev_tool_approval = session.has_pending_tool_approval;
        let prev_network_prompts = session.pending_network_prompts.len();
        let was_terminal = matches!(
            session.status.as_str(),
            "completed" | "failed" | "stopped" | "reconciliation_required"
        );
        session.last_worker_sequence = Some(envelope.sequence);
        session.last_sequence = stored_sequence;
        let mut stored_envelope = envelope.clone();
        stored_envelope.sequence = stored_sequence;
        super::status::apply_observed_event(&mut session, &stored_envelope.event);
        let is_status_changed = session.status != prev_status
            || session.has_pending_tool_approval != prev_tool_approval
            || session.pending_network_prompts.len() != prev_network_prompts
            || matches!(
                stored_envelope.event,
                HarnessEvent::TurnCompleted { .. } | HarnessEvent::Ready { .. }
            );
        machine.received_events = sequence;
        let mut changes = vec![
            change("machines", machine_id, Some(machine_doc.revision), &machine)?,
            change(
                "sessions",
                &session.id.to_string(),
                Some(session_doc.revision),
                &session,
            )?,
            change(
                "session_events",
                &format!("{}-{:020}", session.id, stored_sequence),
                None,
                &stored_envelope,
            )?,
            change("received_events", &transport_id, None, &envelope)?,
        ];
        changes.extend(
            self.workspace_event_changes(machine_id, &session, &stored_envelope.event)
                .await?,
        );
        changes.extend(
            self.confirm_session_control(session.id, &stored_envelope.event)
                .await?,
        );
        changes.extend(
            self.notifications_for(session.owner_id, &stored_envelope, was_terminal)
                .await?,
        );
        let archive = match (workspace, fingerprint) {
            (Some(blob), Some(key)) => {
                changes.push(change(
                    "received_checkpoint_files",
                    &transport_id,
                    None,
                    &key,
                )?);
                self.checkpoint_workspace_changes(&session, &stored_envelope, blob, &key)
                    .await?
            }
            _ => Vec::new(),
        };
        changes.extend(
            self.checkpoint_change(
                &stored_envelope,
                !archive.is_empty(),
                machine.next_assignment,
            )
            .await?,
        );
        changes.extend(archive);
        changes.extend(self.child_outcome(&stored_envelope).await?);
        let is_terminal = matches!(
            session.status.as_str(),
            "completed" | "failed" | "stopped" | "reconciliation_required"
        );
        self.store.apply(changes).await?;
        drop(guard);
        self.streams
            .publish_session(session.id, SessionSignal::Event(stored_envelope));
        if is_status_changed {
            self.streams.publish_session(
                session.id,
                SessionSignal::Status {
                    status: session.status,
                    failure_reason: session.failure_reason,
                    last_sequence: session.last_sequence,
                    end_status: None,
                },
            );
            self.streams.publish_catalog(
                session.owner_id,
                CatalogSignal::Upsert {
                    session_id: session.id,
                },
            );
        }
        if is_terminal {
            self.egress_sessions.remove(session.id);
            self.egress_prompts.cancel_session(session.id);
            let _ = self.revoke_session_tool_tokens(session.id).await;
            self.revoke_session_previews(session.id).await;
        }
        Ok(sequence)
    }
}
