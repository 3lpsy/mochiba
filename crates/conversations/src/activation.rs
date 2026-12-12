use crate::{
    ConversationControlGuard as _, ConversationPreview as _, retained::ensure_retained_binding,
};
use gatehouse_conversation::{ConfirmSwitch, Conversation, ConversationChild, SwitchPreview};
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionRecord,
    service::change,
    streams::{CatalogSignal, SessionSignal},
};
pub(super) async fn activate_child(
    server: &Gatehouse,
    actor: &Principal,
    conversation: &Conversation,
    confirmation: &ConfirmSwitch,
    preview: &SwitchPreview,
) -> Result<(), ServerError> {
    let transition = conversation
        .transition
        .as_ref()
        .ok_or(ServerError::Conflict)?;
    let (conversation_id, destination_status) = {
        let _guard = server.mutation.lock().await;
        activate_child_locked(
            server,
            actor,
            conversation,
            transition,
            confirmation,
            preview,
        )
        .await?
    };
    server.streams.publish_catalog(
        actor.actor_id,
        CatalogSignal::Upsert {
            session_id: conversation_id,
        },
    );
    if let Some((status, failure_reason, last_sequence)) = destination_status {
        server.streams.publish_session(
            conversation_id,
            SessionSignal::Status {
                status,
                failure_reason,
                last_sequence,
                end_status: None,
            },
        );
    }
    Ok(())
}

type StatusSnapshot = (String, Option<String>, u64);

async fn activate_child_locked(
    server: &Gatehouse,
    actor: &Principal,
    conversation: &Conversation,
    transition: &gatehouse_conversation::SwitchTransition,
    confirmation: &ConfirmSwitch,
    preview: &SwitchPreview,
) -> Result<(gatehouse_wire::SessionId, Option<StatusSnapshot>), ServerError> {
    // Permissions are checked again after waiting for a runtime to become ready.
    server
        .switch_start(actor, conversation, &confirmation.request)
        .await?;
    if preview.retained_session_id.is_some() {
        ensure_retained_binding(server, actor, transition.destination, &confirmation.request)
            .await?;
    }
    if server
        .effective_session_policy(actor, transition.destination)
        .await?
        != preview.effective_approval_policy
    {
        return Err(ServerError::Conflict);
    }
    let (doc, mut current): (_, Conversation) = server
        .document("conversations", &conversation.id.to_string())
        .await?;
    if current.transition.as_ref().map(|value| value.id) != Some(transition.id) {
        return Err(ServerError::Conflict);
    }
    if !current
        .children
        .iter()
        .any(|child| child.session_id == transition.destination)
    {
        current.children.push(ConversationChild {
            session_id: transition.destination,
            target: preview.target.clone(),
            acknowledged_cursor: 0,
            last_event_sequence: 0,
            last_message_sequence: 0,
        });
    }
    current.active_session_id = transition.destination;
    current.transition = None;
    let pending = super::commands::PendingTransfer {
        conversation_id: current.id,
        plan: preview.transfer.clone(),
        command_id: None,
        max_added_input_bytes: confirmation.request.transfer.max_input_tokens
            - confirmation.request.transfer.reserve_tokens,
    };
    let prior = server
        .store
        .get(
            "conversation_transfers",
            &transition.destination.to_string(),
        )
        .await?;
    let mut changes = vec![
        change(
            "conversations",
            &current.id.to_string(),
            Some(doc.revision),
            &current,
        )?,
        change(
            "conversation_transfers",
            &transition.destination.to_string(),
            prior.map(|row| row.revision),
            &pending,
        )?,
    ];
    if server
        .conversation_id(transition.destination)
        .await?
        .is_none()
    {
        changes.push(change(
            "session_conversations",
            &transition.destination.to_string(),
            None,
            &current.id,
        )?);
    }
    server.store.apply(changes).await?;
    let dest_status = server
        .document::<SessionRecord>("sessions", &transition.destination.to_string())
        .await
        .ok()
        .map(|(_, record)| (record.status, record.failure_reason, record.last_sequence));
    Ok((current.id, dest_status))
}
