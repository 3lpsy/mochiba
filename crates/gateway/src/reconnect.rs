use gatehouse_store::Change;
use gatehouse_wire::{ActorId, CommandEnvelope, CommandId, HarnessCommand, SessionId};
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord, change, now,
    streams::{AuthRevocationEvent, CatalogSignal, SessionSignal},
};

const MAX_RECONNECT_REVOCATIONS: usize = 45;

pub(super) struct ReconnectNotice {
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub last_sequence: u64,
}

/// Queues Terminate assignments for sessions marked revoked while this orchestrator was offline.
pub(super) async fn pending_revocation_changes(
    server: &Gatehouse,
    machine: &mut Machine,
) -> Result<(Vec<Change>, Vec<ReconnectNotice>), ServerError> {
    let mut changes = Vec::new();
    let mut notices = Vec::new();
    let mut queued = 0;
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("sessions", after.as_deref(), 200)
            .await?;
        for document in page.documents {
            let mut session: SessionRecord =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if session.machine_id != machine.id
                || !session.revocation_pending
                || matches!(
                    session.status.as_str(),
                    "completed" | "failed" | "stopped" | "reconciliation_required"
                )
            {
                continue;
            }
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
            notices.push(ReconnectNotice {
                session_id: session.id,
                owner_id: session.owner_id,
                last_sequence: session.last_sequence,
            });
            changes.push(change(
                "assignments",
                &format!("{}-{sequence:020}", machine.id),
                None,
                &command,
            )?);
            changes.push(change(
                "sessions",
                &document.id,
                Some(document.revision),
                &session,
            )?);
            queued += 1;
            if queued >= MAX_RECONNECT_REVOCATIONS {
                return Ok((changes, notices));
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok((changes, notices))
}

pub(super) fn publish_hello_notices(
    server: &Gatehouse,
    reconciled: Vec<ReconnectNotice>,
    revoked: Vec<ReconnectNotice>,
) {
    for notice in reconciled {
        server.streams.publish_session(
            notice.session_id,
            SessionSignal::Status {
                status: "reconciliation_required".into(),
                failure_reason: None,
                last_sequence: notice.last_sequence,
                end_status: None,
            },
        );
        server.streams.publish_catalog(
            notice.owner_id,
            CatalogSignal::Upsert {
                session_id: notice.session_id,
            },
        );
    }
    for notice in revoked {
        server.streams.publish_session(
            notice.session_id,
            SessionSignal::Status {
                status: "stopping".into(),
                failure_reason: None,
                last_sequence: notice.last_sequence,
                end_status: None,
            },
        );
        server.streams.publish_catalog(
            notice.owner_id,
            CatalogSignal::Upsert {
                session_id: notice.session_id,
            },
        );
        server
            .streams
            .publish_revocation(AuthRevocationEvent::SessionRevoked {
                session_id: notice.session_id,
            });
    }
}

pub(super) struct AssignmentStatusNotice {
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub status: String,
    pub failure_reason: Option<String>,
    pub last_sequence: u64,
}

pub(super) fn publish_assignment_notices(
    server: &Gatehouse,
    chat_message: Option<(SessionId, CommandId, u64)>,
    is_success: bool,
    failure: Option<orch_control::AssignmentFailure>,
    status_notice: Option<AssignmentStatusNotice>,
) {
    if let Some((session_id, command_id, sequence)) = chat_message {
        let delivery_status = if is_success { "accepted" } else { "rejected" }.into();
        let rejection_reason = if is_success {
            None
        } else {
            Some(failure.map_or_else(
                || "The orchestrator rejected this message. Check the session status and orchestrator logs.".into(),
                |reason| reason.message().into(),
            ))
        };
        server.streams.publish_session(
            session_id,
            SessionSignal::MessageStatus {
                sequence,
                command_id,
                delivery_status,
                rejection_reason,
            },
        );
    }
    if let Some(notice) = status_notice {
        server.streams.publish_session(
            notice.session_id,
            SessionSignal::Status {
                status: notice.status,
                failure_reason: notice.failure_reason,
                last_sequence: notice.last_sequence,
                end_status: None,
            },
        );
        server.streams.publish_catalog(
            notice.owner_id,
            CatalogSignal::Upsert {
                session_id: notice.session_id,
            },
        );
    }
}
