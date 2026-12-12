use crate::{
    ConversationCheckpointsRecords as _,
    checkpoints::{chunks::inherited_checkpoint_rows, records::checkpoint_origin},
    history::canonical_history_until,
};
use gatehouse_conversation::{HistoryEntry, RestoredHistory, TurnCheckpoint};
use gatehouse_wire::{HarnessEvent, SessionAction, SessionId};
use mochiba_sessions::{SessionEvents as _, SessionMessages as _};
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::{collections::BTreeSet, future::Future};

const MAX_HISTORY_BYTES: usize = 32 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;

pub trait ConversationCheckpointsHistory {
    /// Walk immutable parent boundaries oldest first. A recovery never calls the former runtime.
    fn checkpoint_history(
        &self,
        actor: &Principal,
        checkpoint: TurnCheckpoint,
    ) -> impl Future<Output = Result<Vec<HistoryEntry>, ServerError>> + Send;
    fn restored_history(
        &self,
        actor: &Principal,
        session: SessionId,
        after: u64,
    ) -> impl Future<Output = Result<Option<RestoredHistory>, ServerError>> + Send;
}

impl ConversationCheckpointsHistory for Gatehouse {
    async fn checkpoint_history(
        &self,
        actor: &Principal,
        checkpoint: TurnCheckpoint,
    ) -> Result<Vec<HistoryEntry>, ServerError> {
        self.checkpoint_access(actor, checkpoint.session_id, SessionAction::Observe)
            .await?;
        let mut result = Vec::new();
        if let Some(prior) = checkpoint.prior {
            self.checkpoint_access(actor, prior.root, SessionAction::Observe)
                .await?;
            result = canonical_history_until(self, prior.root, prior.cursor).await?;
        }
        let mut bytes = result.iter().map(|entry| entry.text.len()).sum::<usize>();
        {
            let mut events = Vec::new();
            let mut after = checkpoint.prior.map_or(0, |prior| prior.last_event);
            while after < checkpoint.sequence {
                let page = self
                    .session_events(actor, &checkpoint.session_id.to_string(), after)
                    .await?;
                if page.is_empty() {
                    return Err(ServerError::Conflict);
                }
                after = page.last().ok_or(ServerError::Unavailable)?.sequence;
                for event in page
                    .into_iter()
                    .take_while(|event| event.sequence <= checkpoint.sequence)
                {
                    bytes += serde_json::to_vec(&event)
                        .map_err(|_| ServerError::Unavailable)?
                        .len();
                    if bytes > MAX_HISTORY_BYTES || events.len() >= MAX_ROWS {
                        return Err(ServerError::Invalid);
                    }
                    events.push(event);
                }
            }
            if !matches!(events.last().map(|e| &e.event), Some(HarnessEvent::TurnCompleted{turn_id,..}) if *turn_id==checkpoint.turn_id)
            {
                return Err(ServerError::Conflict);
            }
            let completed = events
                .iter()
                .filter_map(|e| {
                    if let HarnessEvent::TurnCompleted { turn_id, .. } = e.event {
                        Some(turn_id)
                    } else {
                        None
                    }
                })
                .collect::<BTreeSet<_>>();
            let messages =
                checkpoint_inputs(self, actor, checkpoint, &completed, &mut bytes).await?;
            events.retain(|event| {
                super::super::history_projection::event_turn(&event.event)
                    .is_some_and(|id| completed.contains(&id))
            });
            for (_, role, text) in super::super::history_projection::project(&messages, &events)? {
                if result.len() >= MAX_ROWS {
                    return Err(ServerError::Invalid);
                }
                result.push(HistoryEntry {
                    cursor: result.len() as u64 + 1,
                    session_id: checkpoint.session_id,
                    role,
                    text,
                });
            }
        }
        Ok(result)
    }
    async fn restored_history(
        &self,
        actor: &Principal,
        session: SessionId,
        after: u64,
    ) -> Result<Option<RestoredHistory>, ServerError> {
        self.checkpoint_access(actor, session, SessionAction::Observe)
            .await?;
        let Some(origin) = checkpoint_origin(self, session).await? else {
            return Ok(None);
        };
        let mut items = inherited_checkpoint_rows(self, session, after, 51).await?;
        let next = if items.len() > 50 {
            items.pop();
            items.last().map(|item| item.cursor)
        } else {
            None
        };
        Ok(Some(RestoredHistory {
            checkpoint: origin.checkpoint,
            items,
            next,
        }))
    }
}
async fn checkpoint_inputs(
    server: &Gatehouse,
    actor: &Principal,
    checkpoint: TurnCheckpoint,
    completed: &BTreeSet<gatehouse_wire::TurnId>,
    bytes: &mut usize,
) -> Result<Vec<mochiba_sessions::UserMessage>, ServerError> {
    let boundary = server
        .store
        .get(
            "turn_checkpoints",
            &format!("{}-{:020}", checkpoint.session_id, checkpoint.sequence),
        )
        .await?
        .map(|row| serde_json::from_value::<super::records::StoredCheckpoint>(row.value))
        .transpose()
        .map_err(|_| ServerError::Unavailable)?
        .and_then(|stored| stored.last_assignment);
    let mut saw_checkpoint_turn = false;
    let mut messages = Vec::new();
    let mut cursor = checkpoint.prior.map(|prior| prior.last_message);
    loop {
        let page = server
            .session_messages(actor, checkpoint.session_id, cursor)
            .await?;
        let mut at_boundary = false;
        for item in page.items {
            if boundary.is_some_and(|end| item.sequence > end)
                || (boundary.is_none() && saw_checkpoint_turn && item.turn_id != checkpoint.turn_id)
            {
                at_boundary = true;
                break;
            }
            if completed.contains(&item.turn_id) {
                *bytes += item.text.len();
                saw_checkpoint_turn |= item.turn_id == checkpoint.turn_id;
                if *bytes > MAX_HISTORY_BYTES || messages.len() >= MAX_ROWS {
                    return Err(ServerError::Invalid);
                }
                messages.push(item);
            }
        }
        cursor = page.next;
        if at_boundary || cursor.is_none() {
            break;
        }
    }
    Ok(messages)
}
