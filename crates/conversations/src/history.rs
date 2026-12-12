use crate::checkpoints::chunks::inherited_checkpoint_rows;
use gatehouse_conversation::{Conversation, HistoryEntry};
use gatehouse_wire::HarnessEvent;
use mochiba_sessions::{SessionEvents as _, SessionMessages as _};
use mochiba_state::{Gatehouse, Principal, ServerError, service::change};
use std::future::Future;

pub trait ConversationHistory {
    fn canonical_history(
        &self,
        conversation: &Conversation,
    ) -> impl Future<Output = Result<Vec<HistoryEntry>, ServerError>> + Send;
}

impl ConversationHistory for Gatehouse {
    async fn canonical_history(
        &self,
        conversation: &Conversation,
    ) -> Result<Vec<HistoryEntry>, ServerError> {
        canonical_history_until(self, conversation.history_id(), conversation.history_cursor).await
    }
}
pub(super) async fn snapshot_history(
    server: &Gatehouse,
    actor: &Principal,
    conversation: &mut Conversation,
) -> Result<(), ServerError> {
    let index = conversation
        .children
        .iter()
        .position(|child| child.session_id == conversation.active_session_id)
        .ok_or(ServerError::Unavailable)?;
    let child = &conversation.children[index];
    let session = child.session_id;
    let mut events = Vec::new();
    let mut after = child.last_event_sequence;
    loop {
        let page = server
            .session_events(actor, &session.to_string(), after)
            .await?;
        if page.is_empty() {
            break;
        }
        after = page.last().ok_or(ServerError::Unavailable)?.sequence;
        events.extend(page);
        if events.len() > 100_000 {
            return Err(ServerError::Invalid);
        }
    }
    let mut messages = Vec::new();
    let mut cursor = Some(child.last_message_sequence);
    loop {
        let page = server.session_messages(actor, session, cursor).await?;
        messages.extend(page.items);
        if messages.len() > 10_000 {
            return Err(ServerError::Invalid);
        }
        let Some(next) = page.next else {
            break;
        };
        cursor = Some(next);
    }
    let rows = super::history_projection::project(&messages, &events)?;
    append_canonical_rows(server, conversation, session, rows).await?;
    let child = &mut conversation.children[index];
    child.last_event_sequence = after;
    child.last_message_sequence = messages
        .last()
        .map_or(child.last_message_sequence, |message| message.sequence);
    if let Some(model) = events.iter().rev().find_map(|event| match &event.event {
        HarnessEvent::ModelChanged { model } => Some(model.clone()),
        _ => None,
    }) {
        child.target.model = Some(model);
    }
    if server
        .store
        .get("conversation_transfers", &session.to_string())
        .await?
        .is_none()
    {
        child.acknowledged_cursor = conversation.history_cursor;
    }
    let document = server
        .store
        .get("conversations", &conversation.id.to_string())
        .await?
        .ok_or(ServerError::Unavailable)?;
    server
        .save(
            "conversations",
            &conversation.id.to_string(),
            Some(document.revision),
            conversation,
        )
        .await
}

async fn append_canonical_rows(
    server: &Gatehouse,
    conversation: &mut Conversation,
    session: gatehouse_wire::SessionId,
    rows: Vec<(String, String, String)>,
) -> Result<(), ServerError> {
    for (source, role, text) in rows {
        let source_key = format!("{session}-{source}");
        if server
            .store
            .get("conversation_sources", &source_key)
            .await?
            .is_some()
        {
            continue;
        }
        conversation.history_cursor = conversation
            .history_cursor
            .checked_add(1)
            .ok_or(ServerError::Invalid)?;
        let entry = HistoryEntry {
            cursor: conversation.history_cursor,
            session_id: session,
            role,
            text,
        };
        let document = server
            .store
            .get("conversations", &conversation.id.to_string())
            .await?
            .ok_or(ServerError::Unavailable)?;
        server
            .store
            .apply(vec![
                change(
                    "conversation_history",
                    &format!("{}-{:020}", conversation.history_id(), entry.cursor),
                    None,
                    &entry,
                )?,
                change("conversation_sources", &source_key, None, &entry.cursor)?,
                change(
                    "conversations",
                    &conversation.id.to_string(),
                    Some(document.revision),
                    conversation,
                )?,
            ])
            .await?;
    }
    Ok(())
}

pub(crate) async fn canonical_history_until(
    server: &Gatehouse,
    root: gatehouse_wire::SessionId,
    through: u64,
) -> Result<Vec<HistoryEntry>, ServerError> {
    let mut result = inherited_checkpoint_rows(server, root, 0, 100_000).await?;
    result.retain(|entry| entry.cursor <= through);
    let mut bytes = result.iter().map(|entry| entry.text.len()).sum::<usize>();
    let mut cursor = result
        .last()
        .map(|entry| format!("{root}-{:020}", entry.cursor));

    loop {
        let page = server
            .store
            .list_prefix(
                "conversation_history",
                &format!("{root}-"),
                cursor.as_deref(),
                100,
            )
            .await?;
        for document in page.documents {
            let entry: HistoryEntry =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if entry.cursor > through {
                return Ok(result);
            }
            bytes += entry.text.len();
            if bytes > 32 * 1024 * 1024 || result.len() >= 100_000 {
                return Err(ServerError::Invalid);
            }
            result.push(entry);
        }
        let Some(next) = page.next else {
            break;
        };
        cursor = Some(next);
    }
    Ok(result)
}
