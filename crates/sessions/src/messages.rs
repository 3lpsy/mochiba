use crate::SessionAdmission as _;
use gatehouse_wire::{CommandEnvelope, HarnessCommand, SessionId};
pub use gatehouse_wire::{MessageImage, MessagePage, UserMessage};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{change, now},
};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize)]
struct StoredMessage {
    session_id: SessionId,
    machine_id: String,
    expires_at: u64,
    message: UserMessage,
}

pub fn message_projection(
    envelope: &CommandEnvelope,
    machine_id: &str,
    sequence: u64,
    attachments: Vec<gatehouse_wire::MessageAttachment>,
) -> Result<Option<gatehouse_store::Change>, ServerError> {
    Ok(
        message_projection_with_record(envelope, machine_id, sequence, attachments)?
            .map(|(change, _)| change),
    )
}

pub fn message_projection_with_record(
    envelope: &CommandEnvelope,
    machine_id: &str,
    sequence: u64,
    attachments: Vec<gatehouse_wire::MessageAttachment>,
) -> Result<Option<(gatehouse_store::Change, UserMessage)>, ServerError> {
    let attachment_ids: std::collections::BTreeSet<_> =
        attachments.iter().map(|att| att.attachment_id).collect();
    let (turn_id, text, images) = match &envelope.command {
        HarnessCommand::SendMessage { turn_id, text }
        | HarnessCommand::SteerMessage { turn_id, text } => (*turn_id, text, Vec::new()),
        HarnessCommand::SendRichMessage {
            turn_id,
            text,
            images,
        } => (
            *turn_id,
            text,
            images
                .iter()
                // Exclude attachment-backed preview IDs so legacy `/images/{id}` is never queried for them.
                .filter(|image| !attachment_ids.contains(&image.image_id))
                .map(|image| MessageImage {
                    image_id: image.image_id,
                    media_type: image.media_type.clone(),
                })
                .collect(),
        ),
        _ => return Ok(None),
    };
    let timestamp = now();
    let message = UserMessage {
        sequence,
        command_id: envelope.command_id,
        turn_id,
        text: text.clone(),
        images,
        attachments,
        submitted_at_unix_ms: timestamp * 1000,
        delivery_status: "pending".into(),
        rejection_reason: None,
    };
    let record = StoredMessage {
        session_id: envelope.session_id,
        machine_id: machine_id.into(),
        expires_at: timestamp + 300,
        message: message.clone(),
    };
    Ok(Some((
        change(
            "session_messages",
            &format!("{}-{sequence:020}", envelope.session_id),
            None,
            &record,
        )?,
        message,
    )))
}
pub trait SessionMessages {
    /// Return only the owner's submitted chat messages, never arbitrary assignments.
    fn session_messages(
        &self,
        actor: &Principal,
        id: SessionId,
        after: Option<u64>,
    ) -> impl Future<Output = Result<MessagePage, ServerError>> + Send;
}

impl SessionMessages for Gatehouse {
    async fn session_messages(
        &self,
        actor: &Principal,
        id: SessionId,
        after: Option<u64>,
    ) -> Result<MessagePage, ServerError> {
        let session = self.session(actor, &id.to_string()).await?;
        if session.value.owner_id != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        let prefix = format!("{id}-");
        let cursor = after.map(|sequence| format!("{prefix}{sequence:020}"));
        let page = self
            .store
            .list_prefix("session_messages", &prefix, cursor.as_deref(), 4)
            .await?;
        let mut items = Vec::new();
        for document in page.documents {
            let mut record: StoredMessage =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if record.session_id != id {
                return Err(ServerError::Unavailable);
            }
            let result = self
                .store
                .get(
                    "assignment_results",
                    &format!("{}-{:020}", record.machine_id, record.message.sequence),
                )
                .await?;
            record.message.delivery_status = match result {
                Some(result) => match result.value.as_bool() {
                    Some(true) => "accepted",
                    Some(false) => "rejected",
                    None => return Err(ServerError::Unavailable),
                },
                None if now() >= record.expires_at => "unconfirmed",
                None => "pending",
            }
            .into();
            if record.message.delivery_status == "rejected" {
                let key = format!("{}-{:020}", record.machine_id, record.message.sequence);
                record.message.rejection_reason = if let Some(document) =
                    self.store.get("assignment_failures", &key).await?
                {
                    let reason: orch_control::AssignmentFailure =
                        serde_json::from_value(document.value)
                            .map_err(|_| ServerError::Unavailable)?;
                    Some(reason.message().into())
                } else {
                    Some("The orchestrator rejected this message. Check the session status and orchestrator logs.".into())
                };
            }
            items.push(record.message);
        }
        let next = page
            .next
            .map(|key| {
                key.strip_prefix(&prefix)
                    .ok_or(ServerError::Unavailable)?
                    .parse()
                    .map_err(|_| ServerError::Unavailable)
            })
            .transpose()?;
        Ok(MessagePage { items, next })
    }
}
