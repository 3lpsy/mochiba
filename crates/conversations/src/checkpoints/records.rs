use crate::ConversationCheckpointsLegacy as _;
use gatehouse_conversation::{CheckpointPage, RestoreScope, TurnCheckpoint};
use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionAction, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::{SessionAdmission as _, SessionEvents as _};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord, service::change};
use mochiba_workspaces::WorkspaceBindings as _;
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointOrigin {
    pub checkpoint: TurnCheckpoint,
    pub scope: RestoreScope,
    pub(super) chunks: Vec<super::chunks::HistoryChunk>,
}

pub trait ConversationCheckpointsRecords {
    fn checkpoint_access(
        &self,
        actor: &Principal,
        session: SessionId,
        action: SessionAction,
    ) -> impl Future<Output = Result<SessionRecord, ServerError>> + Send;
    fn checkpoint_change(
        &self,
        event: &EventEnvelope,
        has_workspace_changeset: bool,
        last_assignment: u64,
    ) -> impl Future<Output = Result<Option<gatehouse_store::Change>, ServerError>> + Send;
    fn turn_checkpoints(
        &self,
        actor: &Principal,
        id: SessionId,
        after: Option<u64>,
    ) -> impl Future<Output = Result<CheckpointPage, ServerError>> + Send;
    fn checkpoint_workspace_changes(
        &self,
        session: &SessionRecord,
        event: &EventEnvelope,
        workspace: mochiba_checkpoint::PackedWorkspace,
        key: &str,
    ) -> impl Future<Output = Result<Vec<gatehouse_store::Change>, ServerError>> + Send;
}

impl ConversationCheckpointsRecords for Gatehouse {
    async fn checkpoint_access(
        &self,
        actor: &Principal,
        session: SessionId,
        action: SessionAction,
    ) -> Result<SessionRecord, ServerError> {
        let record = self.session(actor, &session.to_string()).await?.value;
        let (_, profile): (_, Profile) = self
            .document("profiles", &record.start.request.profile_id.to_string())
            .await?;
        if record.owner_id != actor.actor_id
            || !actor.is_profile_allowed(profile.id)
            || !actor.is_target_allowed(&record.start.request.execution)
            || !profile.enabled
            || !profile.allowed_actions.contains(&action)
            || !record.start.request.allowed_actions.contains(&action)
        {
            return Err(ServerError::Forbidden);
        }
        Ok(record)
    }
    async fn checkpoint_change(
        &self,
        event: &EventEnvelope,
        has_workspace_changeset: bool,
        last_assignment: u64,
    ) -> Result<Option<gatehouse_store::Change>, ServerError> {
        let HarnessEvent::TurnCompleted { turn_id, .. } = event.event else {
            return Ok(None);
        };
        let prior = if let Some(root) = self.conversation_id(event.session_id).await? {
            let (_, conversation): (_, gatehouse_conversation::Conversation) =
                self.document("conversations", &root.to_string()).await?;
            conversation
                .children
                .iter()
                .find(|child| child.session_id == event.session_id)
                .map(|child| gatehouse_conversation::ConversationBoundary {
                    root: conversation.history_id(),
                    cursor: conversation.history_cursor,
                    last_event: child.last_event_sequence,
                    last_message: child.last_message_sequence,
                })
        } else {
            None
        };
        let checkpoint = TurnCheckpoint {
            prior,
            session_id: event.session_id,
            turn_id,
            sequence: event.sequence,
            created_at_unix_ms: event.emitted_at_unix_ms,
            has_workspace_changeset,
        };
        let stored = StoredCheckpoint {
            checkpoint,
            last_assignment: Some(last_assignment),
        };
        Ok(Some(change(
            "turn_checkpoints",
            &format!("{}-{:020}", event.session_id, event.sequence),
            None,
            &stored,
        )?))
    }
    async fn turn_checkpoints(
        &self,
        actor: &Principal,
        id: SessionId,
        after: Option<u64>,
    ) -> Result<CheckpointPage, ServerError> {
        self.checkpoint_access(actor, id, SessionAction::Observe)
            .await?;
        let after = after.unwrap_or(0);
        let events = self.session_events(actor, &id.to_string(), after).await?;
        let mut next = events
            .last()
            .filter(|_| events.len() == 100)
            .map(|e| e.sequence);
        let mut items = Vec::new();
        for event in events {
            if matches!(event.event, HarnessEvent::TurnCompleted { .. }) {
                match self.checkpoint_at(actor, id, event.sequence).await {
                    Ok(item) => items.push(item),
                    Err(ServerError::NotFound) => continue,
                    Err(error) => return Err(error),
                }
                if items.len() == 50 {
                    next = Some(event.sequence);
                    break;
                }
            }
        }
        Ok(CheckpointPage { items, next })
    }
    async fn checkpoint_workspace_changes(
        &self,
        session: &SessionRecord,
        event: &EventEnvelope,
        workspace: mochiba_checkpoint::PackedWorkspace,
        key: &str,
    ) -> Result<Vec<gatehouse_store::Change>, ServerError> {
        if !matches!(
            event.event,
            HarnessEvent::TurnCompleted { .. } | HarnessEvent::Ready { .. }
        ) || !workspace.is_bounded()
        {
            return Err(ServerError::Invalid);
        }
        let Some(user) = self
            .store
            .get("users", &session.owner_id.to_string())
            .await?
        else {
            return Ok(vec![]);
        };
        let current: Principal = serde_json::from_value(user.value["principal"].clone())
            .map_err(|_| ServerError::Unavailable)?;
        if user.value["enabled"] != true
            || current.actor_id != session.owner_id
            || !current.is_profile_allowed(session.start.request.profile_id)
            || !current.is_target_allowed(&session.start.request.execution)
        {
            return Ok(vec![]);
        }
        let (_, profile): (_, Profile) = self
            .document("profiles", &session.start.request.profile_id.to_string())
            .await?;
        if !profile.enabled
            || !profile
                .allowed_actions
                .contains(&SessionAction::BrowseFiles)
            || !session
                .start
                .request
                .allowed_actions
                .contains(&SessionAction::BrowseFiles)
            || !self
                .workspace_session_binding(session.id)
                .await?
                .is_some_and(|binding| binding.is_managed && binding.checkpoint_rules.is_some())
        {
            return Ok(vec![]);
        }
        match self
            .ensure_session_workspace_runtime_access(&current, session)
            .await
        {
            Ok(()) => {}
            Err(
                ServerError::Forbidden
                | ServerError::NotFound
                | ServerError::Conflict
                | ServerError::RuntimeUnavailable,
            ) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        }
        let seq = if matches!(event.event, HarnessEvent::Ready { .. }) {
            0
        } else {
            event.sequence
        };
        let id = format!("{}-{seq:020}", session.id);
        if seq == 0 && self.store.get("checkpoint_files", &id).await?.is_some() {
            return Ok(vec![]);
        }
        let mut changes = vec![change("checkpoint_files", &id, None, &key)?];
        if self.store.get("checkpoint_blobs", key).await?.is_none() {
            changes.extend(super::archive::blob_changes(key, &workspace)?);
        }
        Ok(changes)
    }
}
pub(super) async fn checkpoint_origin(
    server: &Gatehouse,
    id: SessionId,
) -> Result<Option<CheckpointOrigin>, ServerError> {
    server
        .store
        .get("checkpoint_origins", &id.to_string())
        .await?
        .map(|row| serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable))
        .transpose()
}

#[derive(Serialize, Deserialize)]
pub(super) struct StoredCheckpoint {
    #[serde(flatten)]
    checkpoint: TurnCheckpoint,
    #[serde(default)]
    pub(super) last_assignment: Option<u64>,
}
