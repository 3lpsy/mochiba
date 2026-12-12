use gatehouse_conversation::ChildOutputPage;
use gatehouse_wire::{HarnessEvent, RequestId, SessionAction, SessionId, TurnId};
use mochiba_conversations::ConversationCheckpointsRecords as _;
use mochiba_sessions::SessionEvents as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;
pub trait DelegationOutput {
    fn child_output(
        &self,
        actor: &Principal,
        source: SessionId,
        run: RequestId,
        child: SessionId,
        after: u64,
    ) -> impl Future<Output = Result<ChildOutputPage, ServerError>> + Send;
}

impl DelegationOutput for Gatehouse {
    async fn child_output(
        &self,
        actor: &Principal,
        source: SessionId,
        run: RequestId,
        child: SessionId,
        after: u64,
    ) -> Result<ChildOutputPage, ServerError> {
        self.checkpoint_access(actor, source, SessionAction::Observe)
            .await?;
        self.checkpoint_access(actor, child, SessionAction::Observe)
            .await?;
        let (_, (parent, batch, turn)): (_, (SessionId, RequestId, TurnId)) = self
            .document("delegation_children", &child.to_string())
            .await?;
        if parent != source || batch != run {
            return Err(ServerError::NotFound);
        }
        let events = self
            .session_events(actor, &child.to_string(), after)
            .await?;
        let mut next = events
            .last()
            .filter(|_| events.len() == 100)
            .map(|e| e.sequence);
        let mut text = String::new();
        let mut previous = after;
        for event in events {
            match event.event {
                HarnessEvent::TextDelta {
                    turn_id,
                    text: part,
                } if turn_id == turn => {
                    if !text.is_empty() && text.len() + part.len() > 65536 {
                        next = Some(previous);
                        break;
                    }
                    text.push_str(&part);
                }
                HarnessEvent::TurnCompleted { turn_id, .. } if turn_id == turn => {
                    next = None;
                    break;
                }
                _ => {}
            }
            previous = event.sequence;
        }
        Ok(ChildOutputPage { text, next })
    }
}
