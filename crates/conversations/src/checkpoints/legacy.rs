use gatehouse_conversation::{Conversation, ConversationBoundary, TurnCheckpoint};
use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::{SessionEvents as _, SessionMessages as _};
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;

pub trait ConversationCheckpointsLegacy {
    fn checkpoint_at(
        &self,
        actor: &Principal,
        session: SessionId,
        sequence: u64,
    ) -> impl Future<Output = Result<TurnCheckpoint, ServerError>> + Send;
    fn last_completed_before(
        &self,
        actor: &Principal,
        session: SessionId,
        sequence: u64,
    ) -> impl Future<Output = Result<u64, ServerError>> + Send;
}

impl ConversationCheckpointsLegacy for Gatehouse {
    async fn checkpoint_at(
        &self,
        actor: &Principal,
        session: SessionId,
        sequence: u64,
    ) -> Result<TurnCheckpoint, ServerError> {
        let key = format!("{session}-{sequence:020}");
        if let Some(row) = self.store.get("turn_checkpoints", &key).await? {
            return serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable);
        }
        let (_, event): (_, EventEnvelope) = self.document("session_events", &key).await?;
        let HarnessEvent::TurnCompleted { turn_id, .. } = event.event else {
            return Err(ServerError::NotFound);
        };
        let prior = if let Some(root) = self.conversation_id(session).await? {
            let (_, conversation): (_, Conversation) =
                self.document("conversations", &root.to_string()).await?;
            let child = conversation
                .children
                .iter()
                .find(|child| child.session_id == session)
                .ok_or(ServerError::Unavailable)?;
            if child.last_event_sequence < sequence {
                Some(ConversationBoundary {
                    root,
                    cursor: conversation.history_cursor,
                    last_event: child.last_event_sequence,
                    last_message: child.last_message_sequence,
                })
            } else {
                // A switched conversation may have returned to this child. Find this turn's own
                // canonical boundary so subsequent visits to the child never leak into a restore.
                let mut after = None;
                let mut message = None;
                while message.is_none() {
                    let page = self.session_messages(actor, session, after).await?;
                    message = page.items.into_iter().find(|row| row.turn_id == turn_id);
                    after = page.next;
                    if after.is_none() {
                        break;
                    }
                }
                let message = message.ok_or(ServerError::NotFound)?;
                let (_, start): (_, u64) = self
                    .document(
                        "conversation_sources",
                        &format!("{session}-message-{}", message.sequence),
                    )
                    .await?;
                let previous_event = self.last_completed_before(actor, session, sequence).await?;
                Some(ConversationBoundary {
                    root,
                    cursor: start.saturating_sub(1),
                    last_event: previous_event,
                    last_message: message.sequence.saturating_sub(1),
                })
            }
        } else {
            None
        };
        Ok(TurnCheckpoint {
            prior,
            session_id: session,
            turn_id,
            sequence,
            created_at_unix_ms: event.emitted_at_unix_ms,
            has_workspace_changeset: false,
        })
    }
    async fn last_completed_before(
        &self,
        actor: &Principal,
        session: SessionId,
        sequence: u64,
    ) -> Result<u64, ServerError> {
        let mut after = 0u64;
        let mut previous = 0;
        while after.saturating_add(1) < sequence {
            let page = self
                .session_events(actor, &session.to_string(), after)
                .await?;
            let Some(last) = page.last() else { break };
            after = last.sequence;
            for row in page.into_iter().take_while(|row| row.sequence < sequence) {
                if matches!(row.event, HarnessEvent::TurnCompleted { .. }) {
                    previous = row.sequence;
                }
            }
        }
        Ok(previous)
    }
}
