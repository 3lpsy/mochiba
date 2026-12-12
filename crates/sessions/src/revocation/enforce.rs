use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand, SessionId};
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord,
    service::{change, now},
    streams::{AuthRevocationEvent, CatalogSignal, SessionSignal},
};

pub(super) enum SessionActionTaken {
    Stopped,
    Cancelled,
    MarkedPending,
    None,
}

pub(super) async fn enforce_session_revocation(
    server: &Gatehouse,
    session_id: SessionId,
    reason: &str,
) -> Result<SessionActionTaken, ServerError> {
    gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionRevoke)
        .with_session(&session_id.to_string())
        .run_result(enforce_traced(server, session_id, reason))
        .await
}

async fn enforce_traced(
    server: &Gatehouse,
    session_id: SessionId,
    reason: &str,
) -> Result<SessionActionTaken, ServerError> {
    let (action, updated) = {
        let _guard = server.mutation.lock().await;
        let key = session_id.to_string();
        let (doc, mut session): (_, SessionRecord) = server.document("sessions", &key).await?;
        if is_terminal(&session.status) || session.status == "stopping" {
            server.egress_sessions.remove(session_id);
            server.egress_prompts.cancel_session(session_id);
            return Ok(SessionActionTaken::None);
        }
        if session.status == "preparing" {
            cancel_queued_session(server, &key, doc.revision, &mut session, reason).await?;
            (SessionActionTaken::Cancelled, session)
        } else {
            let (machine_doc, mut machine): (_, Machine) =
                server.document("machines", &session.machine_id).await?;
            let is_connected = server.connections.lock().await.contains_key(&machine.id)
                && machine.connection_id.is_some()
                && !machine.is_revoked
                && machine.expires_at > now();
            if is_connected {
                enqueue_terminate(
                    server,
                    &key,
                    doc.revision,
                    &mut session,
                    machine_doc.revision,
                    &mut machine,
                    reason,
                )
                .await?;
                (SessionActionTaken::Stopped, session)
            } else if (session.status == "pending" && machine.connection_id.is_none())
                || machine.is_revoked
                || machine.expires_at <= now()
            {
                let is_queued = session.status == "pending" && machine.connection_id.is_none();
                cancel_queued_session(server, &key, doc.revision, &mut session, reason).await?;
                (
                    if is_queued {
                        SessionActionTaken::Cancelled
                    } else {
                        SessionActionTaken::Stopped
                    },
                    session,
                )
            } else if session.revocation_pending {
                server.egress_sessions.remove(session_id);
                server.egress_prompts.cancel_session(session_id);
                return Ok(SessionActionTaken::None);
            } else {
                session.revocation_pending = true;
                session.revocation_reason = Some(reason.to_owned());
                server
                    .save("sessions", &key, Some(doc.revision), &session)
                    .await?;
                (SessionActionTaken::MarkedPending, session)
            }
        }
    };
    server.egress_sessions.remove(updated.id);
    server.egress_prompts.cancel_session(updated.id);
    if updated.egress_placement == gatehouse_wire::EgressPlacement::Orchestrator
        && !updated.egress_credential_ids.is_empty()
    {
        server.egress_control.send_or_queue_revocation(
            &updated.machine_id,
            mochiba_state::egress::EgressControlMessage::RevokeSessionCredentials {
                session_id: updated.id,
                credential_ids: updated.egress_credential_ids.clone(),
            },
        );
    }
    server.streams.publish_session(
        updated.id,
        SessionSignal::Status {
            status: updated.status,
            failure_reason: updated.failure_reason,
            last_sequence: updated.last_sequence,
            end_status: None,
        },
    );
    server.streams.publish_catalog(
        updated.owner_id,
        CatalogSignal::Upsert {
            session_id: updated.id,
        },
    );
    server
        .streams
        .publish_revocation(AuthRevocationEvent::SessionRevoked {
            session_id: updated.id,
        });
    Ok(action)
}

async fn cancel_queued_session(
    server: &Gatehouse,
    key: &str,
    revision: u64,
    session: &mut SessionRecord,
    reason: &str,
) -> Result<(), ServerError> {
    session.status = "stopped".into();
    session.revocation_pending = false;
    session.revocation_reason = Some(reason.to_owned());
    session.failure_reason = Some(format!("Credential access revoked ({reason})."));
    let mut changes = vec![change("sessions", key, Some(revision), session)?];
    if server.store.get("session_releases", key).await?.is_none() {
        changes.push(change("session_releases", key, None, &true)?);
    }
    server.store.apply(changes).await?;
    server.revoke_session_previews(session.id).await;
    server.changed.notify_waiters();
    Ok(())
}

async fn enqueue_terminate(
    server: &Gatehouse,
    key: &str,
    session_revision: u64,
    session: &mut SessionRecord,
    machine_revision: u64,
    machine: &mut Machine,
    reason: &str,
) -> Result<(), ServerError> {
    machine.next_assignment = machine
        .next_assignment
        .checked_add(1)
        .ok_or(ServerError::Conflict)?;
    let sequence = machine.next_assignment;
    let command = orch_control::ServerMessage::Command {
        traceparent: gatehouse_trace_context::traceparent(),
        sequence,
        expires_at_unix_seconds: now() + 300,
        envelope: CommandEnvelope {
            actor_id: session.owner_id,
            session_id: session.id,
            command_id: CommandId::new(),
            command: HarnessCommand::Terminate,
        },
    };
    session.status = "stopping".into();
    session.revocation_pending = false;
    session.revocation_reason = Some(reason.to_owned());
    server
        .store
        .apply(vec![
            change("machines", &machine.id, Some(machine_revision), machine)?,
            change(
                "assignments",
                &format!("{}-{sequence:020}", machine.id),
                None,
                &command,
            )?,
            change("sessions", key, Some(session_revision), session)?,
        ])
        .await?;
    server.revoke_session_previews(session.id).await;
    server.changed.notify_waiters();
    Ok(())
}

pub(super) fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "stopped" | "reconciliation_required"
    )
}
