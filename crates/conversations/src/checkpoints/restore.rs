use super::records::CheckpointOrigin;
use crate::{
    ConversationCheckpointsHistory as _, ConversationCheckpointsLegacy as _,
    ConversationCheckpointsRecords as _, ConversationRecords as _,
    checkpoints::{
        chunks::store_checkpoint_history,
        records::checkpoint_origin,
        workspace::{
            ensure_fresh_checkpoint_destination, ensure_no_file_restore, restore_workspace_files,
        },
    },
};
use gatehouse_conversation::{
    RestoreCheckpoint, RestoreScope, TransferMode, TransferOptions, TurnCheckpoint,
    plan_checkpoint_transfer,
};
use gatehouse_wire::{EnsureValid, SessionAction, SessionId};
use mochiba_state::{Gatehouse, Principal, ServerError, service::change};
use mochiba_workspaces::WorkspaceBindings as _;
use std::future::Future;

pub trait ConversationCheckpointsRestore {
    fn restore_checkpoint(
        &self,
        actor: &Principal,
        source: SessionId,
        sequence: u64,
        request: RestoreCheckpoint,
    ) -> impl Future<Output = Result<TurnCheckpoint, ServerError>> + Send;
}

impl ConversationCheckpointsRestore for Gatehouse {
    async fn restore_checkpoint(
        &self,
        actor: &Principal,
        source: SessionId,
        sequence: u64,
        request: RestoreCheckpoint,
    ) -> Result<TurnCheckpoint, ServerError> {
        request
            .destination
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        if source == request.destination || sequence == 0 {
            return Err(ServerError::Invalid);
        }
        let destination = request.destination;
        if let Some(row) = self
            .store
            .get("checkpoint_forks", &destination.to_string())
            .await?
        {
            let receipt: super::fork::ForkReceipt =
                serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
            if receipt.source != source
                || receipt.sequence != sequence
                || receipt.scope != request.scope
            {
                return Err(ServerError::Conflict);
            }
        }
        self.checkpoint_access(actor, source, SessionAction::Observe)
            .await?;
        let checkpoint = self.checkpoint_at(actor, source, sequence).await?;
        if checkpoint.session_id != source || checkpoint.sequence != sequence {
            return Err(ServerError::Unavailable);
        }
        let entries = self.checkpoint_history(actor, checkpoint).await?;
        let plan = plan_checkpoint_transfer(
            &entries,
            &TransferOptions {
                mode: TransferMode::Recent,
                max_input_tokens: 32768,
                reserve_tokens: 4096,
                handoff_note: String::new(),
            },
        )
        .map_err(|_| ServerError::Invalid)?;
        if request.scope == RestoreScope::ConversationAndFiles {
            restore_workspace_files(self, actor, checkpoint, &request).await?;
        }
        let _guard = self.mutation.lock().await;
        self.checkpoint_access(actor, source, SessionAction::Observe)
            .await?;
        let record = self
            .checkpoint_access(actor, destination, SessionAction::SendInput)
            .await?;
        self.ensure_session_workspace_runtime_access(actor, &record)
            .await?;
        if let Some(existing) = checkpoint_origin(self, destination).await? {
            return if existing.checkpoint == checkpoint && existing.scope == request.scope {
                Ok(checkpoint)
            } else {
                Err(ServerError::Conflict)
            };
        }
        ensure_fresh_checkpoint_destination(self, destination, &record.status).await?;
        if request.scope == RestoreScope::Conversation {
            ensure_no_file_restore(self, destination).await?;
        }
        let mut conversation = self.conversation(actor, destination).await?;
        conversation.history_cursor = entries.len() as u64;
        let chunks = store_checkpoint_history(self, &entries).await?;
        let pending = super::super::commands::PendingTransfer {
            conversation_id: destination,
            plan,
            command_id: None,
            max_added_input_bytes: 32768,
        };
        let id = destination.to_string();
        let mut changes = vec![
            change(
                "checkpoint_origins",
                &id,
                None,
                &CheckpointOrigin {
                    checkpoint,
                    scope: request.scope,
                    chunks,
                },
            )?,
            change("conversations", &id, None, &conversation)?,
            change("session_conversations", &id, None, &destination)?,
            change("conversation_transfers", &id, None, &pending)?,
        ];
        if request.scope == RestoreScope::ConversationAndFiles {
            let row = self
                .store
                .get("checkpoint_restores", &id)
                .await?
                .ok_or(ServerError::Conflict)?;
            changes.push(super::workspace::delete_reservation(&id, row.revision));
        }
        self.store.apply(changes).await?;
        Ok(checkpoint)
    }
}
