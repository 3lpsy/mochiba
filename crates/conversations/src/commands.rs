use crate::checkpoints::workspace::ensure_checkpoint_ready;
use gatehouse_conversation::{Conversation, TransferPlan};
use gatehouse_wire::{CommandEnvelope, CommandId, EnsureValid, HarnessCommand, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{Gatehouse, ServerError, service::change};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingTransfer {
    pub conversation_id: SessionId,
    pub plan: TransferPlan,
    pub command_id: Option<CommandId>,
    pub max_added_input_bytes: u32,
}

pub trait ConversationCommands {
    fn ensure_active_child(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn inject_conversation_context(
        &self,
        envelope: &mut CommandEnvelope,
    ) -> impl Future<Output = Result<Option<gatehouse_store::Change>, ServerError>> + Send;
    fn acknowledge_conversation_context(
        &self,
        assignment: &orch_control::ServerMessage,
        is_success: bool,
    ) -> impl Future<Output = Result<Vec<gatehouse_store::Change>, ServerError>> + Send;
}

impl ConversationCommands for Gatehouse {
    async fn ensure_active_child(&self, session: SessionId) -> Result<(), ServerError> {
        self.ensure_session_not_ending(session).await?;
        ensure_checkpoint_ready(self, session).await?;
        let Some(id) = self.conversation_id(session).await? else {
            return Ok(());
        };
        let (_, conversation): (_, Conversation) =
            self.document("conversations", &id.to_string()).await?;
        if conversation.active_session_id != session || conversation.transition.is_some() {
            return Err(ServerError::Conflict);
        }
        Ok(())
    }
    async fn inject_conversation_context(
        &self,
        envelope: &mut CommandEnvelope,
    ) -> Result<Option<gatehouse_store::Change>, ServerError> {
        let (HarnessCommand::SendMessage { text, .. }
        | HarnessCommand::SendRichMessage { text, .. }) = &mut envelope.command
        else {
            return Ok(None);
        };
        let Some(doc) = self
            .store
            .get("conversation_transfers", &envelope.session_id.to_string())
            .await?
        else {
            return Ok(None);
        };
        let mut pending: PendingTransfer =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if pending.command_id.is_some() {
            return Err(ServerError::Conflict);
        }
        *text = format!("{}\nNew user message:\n{}", pending.plan.context, text);
        if text.len() > pending.max_added_input_bytes as usize {
            return Err(ServerError::Invalid);
        }
        envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
        pending.command_id = Some(envelope.command_id);
        Ok(Some(change(
            "conversation_transfers",
            &envelope.session_id.to_string(),
            Some(doc.revision),
            &pending,
        )?))
    }
    async fn acknowledge_conversation_context(
        &self,
        assignment: &orch_control::ServerMessage,
        is_success: bool,
    ) -> Result<Vec<gatehouse_store::Change>, ServerError> {
        let orch_control::ServerMessage::Command { envelope, .. } = assignment else {
            return Ok(Vec::new());
        };
        let Some(doc) = self
            .store
            .get("conversation_transfers", &envelope.session_id.to_string())
            .await?
        else {
            return Ok(Vec::new());
        };
        let mut pending: PendingTransfer =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if pending.command_id != Some(envelope.command_id) {
            return Ok(Vec::new());
        }
        if !is_success {
            pending.command_id = None;
            return Ok(vec![change(
                "conversation_transfers",
                &envelope.session_id.to_string(),
                Some(doc.revision),
                &pending,
            )?]);
        }
        let (conversation_doc, mut conversation): (_, Conversation) = self
            .document("conversations", &pending.conversation_id.to_string())
            .await?;
        let child = conversation
            .children
            .iter_mut()
            .find(|child| child.session_id == envelope.session_id)
            .ok_or(ServerError::Unavailable)?;
        child.acknowledged_cursor = child.acknowledged_cursor.max(pending.plan.through_cursor);
        Ok(vec![
            change(
                "conversations",
                &conversation.id.to_string(),
                Some(conversation_doc.revision),
                &conversation,
            )?,
            gatehouse_store::Change {
                kind: "conversation_transfers".into(),
                id: envelope.session_id.to_string(),
                expected_revision: Some(doc.revision),
                value: None,
            },
        ])
    }
}
