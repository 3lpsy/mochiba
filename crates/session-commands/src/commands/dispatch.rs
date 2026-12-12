//! `SessionCommands` trait and atomic assignment/projection persistence.

use gatehouse_wire::{CommandEnvelope, MessageAttachment, RequestId, UserMessage};
use mochiba_conversations::{ConversationCommands as _, ConversationControlGuard as _};
use mochiba_session_attachments::SessionAttachments as _;
use mochiba_state::{
    Gatehouse, Machine, Principal, ServerError,
    service::{change, digest, now},
    streams::SessionSignal,
};
use std::future::Future;

use super::authorize::authorize_command;

const MAX_INLINE_REF_CHANGES: usize = 90;

pub trait SessionCommands {
    fn command(
        &self,
        actor: &Principal,
        envelope: CommandEnvelope,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    /// The caller holds the mutation lock; related state commits with the assignment.
    fn dispatch_command(
        &self,
        actor: &Principal,
        envelope: CommandEnvelope,
        related: Vec<gatehouse_store::Change>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    /// Dispatch a user message with validated attachment metadata, fingerprints, and reference tracking.
    fn dispatch_message(
        &self,
        actor: &Principal,
        envelope: CommandEnvelope,
        attachments: Vec<MessageAttachment>,
        attachment_fingerprints: Vec<(RequestId, String)>,
        related: Vec<gatehouse_store::Change>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl SessionCommands for Gatehouse {
    async fn command(
        &self,
        actor: &Principal,
        envelope: CommandEnvelope,
    ) -> Result<(), ServerError> {
        let session_id = envelope.session_id;
        let published = {
            let _guard = self.mutation.lock().await;
            dispatch_locked(self, actor, envelope, Vec::new(), Vec::new(), Vec::new()).await?
        };
        if let Some(message) = published {
            self.streams
                .publish_session(session_id, SessionSignal::Message(message));
        }
        Ok(())
    }

    async fn dispatch_command(
        &self,
        actor: &Principal,
        envelope: CommandEnvelope,
        related: Vec<gatehouse_store::Change>,
    ) -> Result<(), ServerError> {
        let session_id = envelope.session_id;
        let published =
            dispatch_locked(self, actor, envelope, Vec::new(), Vec::new(), related).await?;
        if let Some(message) = published {
            self.streams
                .publish_session(session_id, SessionSignal::Message(message));
        }
        Ok(())
    }

    async fn dispatch_message(
        &self,
        actor: &Principal,
        envelope: CommandEnvelope,
        attachments: Vec<MessageAttachment>,
        attachment_fingerprints: Vec<(RequestId, String)>,
        related: Vec<gatehouse_store::Change>,
    ) -> Result<(), ServerError> {
        let session_id = envelope.session_id;
        let published = {
            let _guard = self.mutation.lock().await;
            dispatch_locked(
                self,
                actor,
                envelope,
                attachments,
                attachment_fingerprints,
                related,
            )
            .await?
        };
        if let Some(message) = published {
            self.streams
                .publish_session(session_id, SessionSignal::Message(message));
        }
        Ok(())
    }
}

/// One command queued for its session's orchestrator: approvals, input, interrupts and stops.
async fn dispatch_locked(
    server: &Gatehouse,
    actor: &Principal,
    envelope: CommandEnvelope,
    attachments: Vec<MessageAttachment>,
    attachment_fingerprints: Vec<(RequestId, String)>,
    related: Vec<gatehouse_store::Change>,
) -> Result<Option<UserMessage>, ServerError> {
    let session_id = envelope.session_id.to_string();
    gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionDispatch)
        .with_session(&session_id)
        .with_action(envelope.command.action().as_str())
        .run_result(dispatch_traced(
            server,
            actor,
            envelope,
            attachments,
            attachment_fingerprints,
            related,
        ))
        .await
}

async fn dispatch_traced(
    server: &Gatehouse,
    actor: &Principal,
    mut envelope: CommandEnvelope,
    attachments: Vec<MessageAttachment>,
    attachment_fingerprints: Vec<(RequestId, String)>,
    related: Vec<gatehouse_store::Change>,
) -> Result<Option<UserMessage>, ServerError> {
    let session = authorize_command(server, actor, &mut envelope, &attachments).await?;
    let fingerprint = command_fingerprint(&envelope, &attachment_fingerprints)?;
    if let Some(receipt) = server
        .store
        .get("commands", &envelope.command_id.to_string())
        .await?
    {
        return if receipt.value.as_str() == Some(&fingerprint) {
            Ok(None)
        } else {
            Err(ServerError::Conflict)
        };
    }
    let (doc, mut machine): (_, Machine) = server.document("machines", &session.machine_id).await?;
    if machine.is_revoked || machine.expires_at <= now() {
        return Err(ServerError::Unavailable);
    }
    machine.next_assignment = machine
        .next_assignment
        .checked_add(1)
        .ok_or(ServerError::Conflict)?;
    let canonical_envelope = envelope.clone();
    let transfer_change = server.inject_conversation_context(&mut envelope).await?;
    let message = orch_control::ServerMessage::Command {
        traceparent: gatehouse_trace_context::traceparent(),
        sequence: machine.next_assignment,
        expires_at_unix_seconds: now() + 300,
        envelope: envelope.clone(),
    };
    let attachment_ids: Vec<RequestId> = attachments.iter().map(|a| a.attachment_id).collect();
    let mut ref_changes = if attachment_ids.is_empty() {
        Vec::new()
    } else {
        server
            .mark_attachments_referenced_changes(actor, envelope.session_id, &attachment_ids)
            .await?
    };
    // Keep every store transaction strictly within the 100-change batch ceiling.
    while ref_changes.len() > MAX_INLINE_REF_CHANGES {
        let split_at = ref_changes.len() - MAX_INLINE_REF_CHANGES;
        let prefix: Vec<_> = ref_changes.drain(..split_at).collect();
        for chunk in prefix.chunks(MAX_INLINE_REF_CHANGES) {
            server.store.apply(chunk.to_vec()).await?;
        }
    }
    let mut changes = vec![
        change(
            "command_assignments",
            &envelope.command_id.to_string(),
            None,
            &(
                envelope.session_id,
                machine.id.clone(),
                machine.next_assignment,
            ),
        )?,
        change("machines", &machine.id, Some(doc.revision), &machine)?,
        change(
            "assignments",
            &format!("{}-{:020}", machine.id, machine.next_assignment),
            None,
            &message,
        )?,
        change(
            "commands",
            &envelope.command_id.to_string(),
            None,
            &fingerprint,
        )?,
    ];
    let projected = mochiba_sessions::message_projection_with_record(
        &canonical_envelope,
        &machine.id,
        machine.next_assignment,
        attachments,
    )?;
    let user_message = if let Some((msg_change, msg)) = projected {
        changes.push(msg_change);
        Some(msg)
    } else {
        None
    };
    changes.extend(ref_changes);
    changes.extend(related);
    changes.extend(transfer_change);
    changes.extend(server.reserve_session_control(&canonical_envelope).await?);
    server.store.apply(changes).await?;
    server.changed.notify_waiters();
    Ok(user_message)
}

fn command_fingerprint(
    envelope: &CommandEnvelope,
    attachment_fingerprints: &[(RequestId, String)],
) -> Result<String, ServerError> {
    if attachment_fingerprints.is_empty() {
        return Ok(digest(
            &serde_json::to_vec(envelope).map_err(|_| ServerError::Invalid)?,
        ));
    }
    let payload = serde_json::to_vec(&(envelope, attachment_fingerprints))
        .map_err(|_| ServerError::Invalid)?;
    Ok(digest(&payload))
}
