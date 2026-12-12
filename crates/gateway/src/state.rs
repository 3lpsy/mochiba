use crate::{
    reconnect::{
        AssignmentStatusNotice, ReconnectNotice, pending_revocation_changes,
        publish_assignment_notices, publish_hello_notices,
    },
    state_helpers::{apply_assignment_status, apply_heartbeat, classify_assignment},
};
use gatehouse_wire::RequestId;
use mochiba_conversations::{ConversationCommands as _, ConversationControlGuard as _};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{Gatehouse, Machine, Profile, ServerError, SessionRecord};
use mochiba_state::{change, now};
use mochiba_workspaces::{WorkspaceArtifactsCache as _, WorkspacePlacementService as _};
use orch_control::{Heartbeat, ServerMessage};
pub trait MachineStream {
    fn accept_hello(
        &self,
        id: &str,
        fingerprint: &str,
        connection: RequestId,
        heartbeat: Heartbeat,
        ack: u64,
        epoch: RequestId,
    ) -> impl Future<Output = Result<u64, ServerError>> + Send;
    fn heartbeat(
        &self,
        id: &str,
        connection: RequestId,
        heartbeat: Heartbeat,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn assignment_result(
        &self,
        id: &str,
        connection: RequestId,
        sequence: u64,
        is_success: bool,
        failure: Option<orch_control::AssignmentFailure>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl MachineStream for Gatehouse {
    async fn accept_hello(
        &self,
        id: &str,
        fingerprint: &str,
        connection: RequestId,
        heartbeat: Heartbeat,
        ack: u64,
        epoch: RequestId,
    ) -> Result<u64, ServerError> {
        let (acknowledged, reconciled, revoked) = {
            let _guard = self.mutation.lock().await;
            let (doc, mut machine): (_, Machine) = self.document("machines", id).await?;
            let (_, profile): (_, Profile) = self
                .document("profiles", &machine.profile_id.to_string())
                .await?;
            self.ensure_worker_access(machine.deployment_id.as_deref(), None)
                .await?;
            if machine.is_revoked
                || !profile.enabled
                || machine.fingerprint != fingerprint
                || machine.expires_at <= now()
                || heartbeat.orchestrator_id != id
                || ack > machine.next_assignment
            {
                return Err(ServerError::Forbidden);
            }
            let mut changes = Vec::new();
            let mut reconciled = Vec::new();
            let mut revoked = Vec::new();
            let changed_epoch = machine.runtime_epoch.is_some_and(|old| old != epoch);
            if !changed_epoch && ack < machine.acknowledged_assignment {
                return Err(ServerError::Conflict);
            }
            if changed_epoch {
                machine.is_draining = ack != machine.acknowledged_assignment
                    || machine.next_assignment != machine.acknowledged_assignment;
                for document in self.store.list("sessions", 1000).await? {
                    let mut session: SessionRecord = serde_json::from_value(document.value)
                        .map_err(|_| ServerError::Unavailable)?;
                    if session.machine_id == id
                        && !matches!(session.status.as_str(), "completed" | "failed" | "stopped")
                    {
                        machine.is_draining = true;
                        session.status = "reconciliation_required".into();
                        session.revocation_pending = false;
                        reconciled.push(ReconnectNotice {
                            session_id: session.id,
                            owner_id: session.owner_id,
                            last_sequence: session.last_sequence,
                        });
                        changes.push(change(
                            "sessions",
                            &document.id,
                            Some(document.revision),
                            &session,
                        )?);
                    }
                }
            } else {
                let (rev_changes, rev_notices) =
                    pending_revocation_changes(self, &mut machine).await?;
                changes.extend(rev_changes);
                revoked = rev_notices;
            }
            machine.connection_id = Some(connection);
            machine.runtime_epoch = Some(epoch);
            apply_heartbeat(&mut machine, heartbeat);
            changes.push(change("machines", id, Some(doc.revision), &machine)?);
            self.store.apply(changes).await?;
            self.connections.lock().await.insert(id.into(), connection);
            (machine.acknowledged_assignment, reconciled, revoked)
        };
        for notice in &reconciled {
            self.revoke_session_previews(notice.session_id).await;
        }
        publish_hello_notices(self, reconciled, revoked);
        Ok(acknowledged)
    }

    async fn heartbeat(
        &self,
        id: &str,
        connection: RequestId,
        heartbeat: Heartbeat,
    ) -> Result<(), ServerError> {
        if heartbeat.orchestrator_id != id {
            return Err(ServerError::Forbidden);
        }
        let _guard = self.mutation.lock().await;
        let (doc, mut machine): (_, Machine) = self.document("machines", id).await?;
        self.ensure_connection(&machine, connection).await?;
        apply_heartbeat(&mut machine, heartbeat);
        self.save("machines", id, Some(doc.revision), &machine)
            .await
    }

    async fn assignment_result(
        &self,
        id: &str,
        connection: RequestId,
        sequence: u64,
        is_success: bool,
        failure: Option<orch_control::AssignmentFailure>,
    ) -> Result<(), ServerError> {
        let (session_id, status, chat_message, status_notice) = {
            let _guard = self.mutation.lock().await;
            let (doc, mut machine): (_, Machine) = self.document("machines", id).await?;
            self.ensure_connection(&machine, connection).await?;
            if sequence == 0
                || sequence > machine.next_assignment
                || (is_success && failure.is_some())
            {
                return Err(ServerError::Forbidden);
            }
            let key = format!("{id}-{sequence:020}");
            if sequence <= machine.acknowledged_assignment {
                let (_, prior): (_, bool) = self.document("assignment_results", &key).await?;
                let prior_failure = self
                    .store
                    .get("assignment_failures", &key)
                    .await?
                    .map(|record| {
                        serde_json::from_value::<orch_control::AssignmentFailure>(record.value)
                    })
                    .transpose()
                    .map_err(|_| ServerError::Unavailable)?;
                return if prior == is_success && prior_failure == failure {
                    Ok(())
                } else {
                    Err(ServerError::Conflict)
                };
            }
            if Some(sequence) != machine.acknowledged_assignment.checked_add(1) {
                return Err(ServerError::Conflict);
            }
            let (_, assignment): (_, ServerMessage) = self.document("assignments", &key).await?;
            let mut transfer_changes = self
                .acknowledge_conversation_context(&assignment, is_success)
                .await?;
            transfer_changes.extend(
                self.acknowledge_workspace_placement(&assignment, is_success, failure)
                    .await?,
            );
            transfer_changes.extend(self.reject_session_control(&assignment, is_success).await?);
            let (session_id, status, chat_message) =
                classify_assignment(assignment, sequence, is_success)?;
            machine.acknowledged_assignment = sequence;
            let mut changes = vec![
                change("machines", id, Some(doc.revision), &machine)?,
                change("assignment_results", &key, None, &is_success)?,
            ];
            if let Some(failure) = failure {
                changes.push(change("assignment_failures", &key, None, &failure)?);
            }
            let mut status_notice = None;
            if let Some(session_id) = session_id {
                let (document, mut session): (_, SessionRecord) =
                    self.document("sessions", &session_id.to_string()).await?;
                if session.machine_id != id {
                    return Err(ServerError::Forbidden);
                }
                let prev_status = session.status.clone();
                if let Some(status) = status {
                    apply_assignment_status(&mut session, status, machine.runtime_epoch, failure);
                }
                if session.status != prev_status {
                    status_notice = Some(AssignmentStatusNotice {
                        session_id,
                        owner_id: session.owner_id,
                        status: session.status.clone(),
                        failure_reason: session.failure_reason.clone(),
                        last_sequence: session.last_sequence,
                    });
                }
                changes.push(change(
                    "sessions",
                    &session_id.to_string(),
                    Some(document.revision),
                    &session,
                )?);
            }
            changes.extend(transfer_changes);
            self.store.apply(changes).await?;
            (session_id, status, chat_message, status_notice)
        };
        if let Some(id) = session_id {
            self.release_workspace_artifact(id, None).await;
            if matches!(status, Some("stopped" | "failed")) {
                self.revoke_session_previews(id).await;
            }
        }
        publish_assignment_notices(self, chat_message, is_success, failure, status_notice);
        Ok(())
    }
}
