use gatehouse_wire::{
    CommandId, EnsureValid, FollowupRequest, QueuedFollowup, SessionAction, SessionId, TurnId,
};
use mochiba_conversations::{ConversationCommands as _, ConversationRecords as _};
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError,
    service::{change, digest, now},
};
use mochiba_workspaces::WorkspaceBindings as _;
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize)]
pub(super) struct Receipt {
    fingerprint: String,
    #[serde(default)]
    pub(super) is_removed: bool,
    pub key: String,
    next_at: u64,
    pub(super) command: CommandId,
    turn: TurnId,
}

impl Receipt {
    fn queued(&self, request: FollowupRequest, session: SessionId) -> QueuedFollowup {
        QueuedFollowup {
            delivery: gatehouse_wire::FollowupDelivery::Queued,
            request,
            session,
            next_at: self.next_at,
            command_id: self.command,
            turn_id: self.turn,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub grant: Principal,
    pub item: QueuedFollowup,
}

pub trait FollowupQueue {
    fn followup_thread(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<gatehouse_conversation::Conversation, ServerError>> + Send;
    fn enqueue_followup(
        &self,
        actor: &Principal,
        id: SessionId,
        request: FollowupRequest,
    ) -> impl Future<Output = Result<QueuedFollowup, ServerError>> + Send;
}

impl FollowupQueue for Gatehouse {
    async fn followup_thread(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<gatehouse_conversation::Conversation, ServerError> {
        let Some(root) = self.conversation_id(session).await? else {
            return self.conversation(actor, session).await;
        };
        let (_, head): (_, gatehouse_conversation::Conversation) =
            self.document("conversations", &root.to_string()).await?;
        if head.owner_id != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        followup_session(self, actor, head.active_session_id).await?;
        Ok(head)
    }
    async fn enqueue_followup(
        &self,
        actor: &Principal,
        id: SessionId,
        request: FollowupRequest,
    ) -> Result<QueuedFollowup, ServerError> {
        request
            .id
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        let clock = now();
        if request.text.trim().is_empty()
            || request.text.len() > 64 * 1024
            || request.text.contains('\0')
            || request.due_at > clock + 366 * 86400
            || request
                .repeat_seconds
                .is_some_and(|s| !(60..=366 * 86400).contains(&s))
        {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        ensure_followup_access(self, actor, id).await?;
        self.ensure_active_child(id).await?;
        let id = self.conversation_id(id).await?.unwrap_or(id);
        let fingerprint = digest(&serde_json::to_vec(&request).map_err(|_| ServerError::Invalid)?);
        let receipt_key = format!("{id}-{}", request.id);
        if let Some(existing) = self.store.get("followup_receipts", &receipt_key).await? {
            let receipt: Receipt =
                serde_json::from_value(existing.value).map_err(|_| ServerError::Unavailable)?;
            return if receipt.fingerprint == fingerprint {
                Ok(receipt.queued(request, id))
            } else {
                Err(ServerError::Conflict)
            };
        }
        let pending = self
            .store
            .list_prefix("followups", &format!("{id}-"), None, 33)
            .await?;
        if pending.documents.len() >= 32 || pending.next.is_some() {
            return Err(ServerError::Conflict);
        }
        let sequence = self
            .store
            .get("followup_sequences", &id.to_string())
            .await?;
        let previous = sequence
            .as_ref()
            .map(|row| row.value.as_u64().ok_or(ServerError::Unavailable))
            .transpose()?
            .unwrap_or(0);
        let next = previous.checked_add(1).ok_or(ServerError::Conflict)?;
        let key = format!("{id}-{next:020}");
        let receipt = Receipt {
            fingerprint,
            is_removed: false,
            key: key.clone(),
            next_at: request.due_at.max(clock),
            command: CommandId::new(),
            turn: TurnId::new(),
        };
        let row = receipt.queued(request, id);
        self.store
            .apply(vec![
                change(
                    "followup_sequences",
                    &id.to_string(),
                    sequence.map(|r| r.revision),
                    &next,
                )?,
                change(
                    "followups",
                    &key,
                    None,
                    &Entry {
                        grant: actor.clone(),
                        item: row.clone(),
                    },
                )?,
                change("followup_receipts", &receipt_key, None, &receipt)?,
            ])
            .await?;
        self.changed.notify_waiters();
        Ok(row)
    }
}
async fn followup_session(
    server: &Gatehouse,
    actor: &Principal,
    id: SessionId,
) -> Result<mochiba_state::SessionRecord, ServerError> {
    let session = server.session(actor, &id.to_string()).await?.value;
    let profile_id = session.start.request.profile_id;
    if !actor.is_profile_allowed(profile_id)
        || !actor.is_target_allowed(&session.start.request.execution)
    {
        return Err(ServerError::Forbidden);
    }
    Ok(session)
}

pub(super) async fn ensure_followup_access(
    server: &Gatehouse,
    actor: &Principal,
    id: SessionId,
) -> Result<(), ServerError> {
    let session = followup_session(server, actor, id).await?;
    let profile_id = session.start.request.profile_id;
    let (_, profile): (_, Profile) = server.document("profiles", &profile_id.to_string()).await?;
    if !profile.enabled
        || !profile.allowed_actions.contains(&SessionAction::SendInput)
        || !session
            .start
            .request
            .allowed_actions
            .contains(&SessionAction::SendInput)
    {
        return Err(ServerError::Forbidden);
    }
    server
        .ensure_session_workspace_runtime_access(actor, &session)
        .await
}
