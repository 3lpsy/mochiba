use gatehouse_wire::{SessionAction, SessionId};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord};
use std::{collections::BTreeSet, future::Future};
pub trait ConversationEndAccess {
    fn conversation_lifecycle_fence(
        &self,
        root: SessionId,
    ) -> impl Future<Output = Result<gatehouse_store::Change, ServerError>> + Send;
}

impl ConversationEndAccess for Gatehouse {
    async fn conversation_lifecycle_fence(
        &self,
        root: SessionId,
    ) -> Result<gatehouse_store::Change, ServerError> {
        let prior = self
            .store
            .get("conversation_lifecycle_fences", &root.to_string())
            .await?;
        mochiba_state::service::change(
            "conversation_lifecycle_fences",
            &root.to_string(),
            prior.map(|row| row.revision),
            &gatehouse_wire::RequestId::new(),
        )
    }
}
pub(crate) async fn ensure_end_access(
    server: &Gatehouse,
    actor: &Principal,
    id: SessionId,
) -> Result<SessionRecord, ServerError> {
    let (_, record): (_, SessionRecord) = server.document("sessions", &id.to_string()).await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &record.start.request.profile_id.to_string())
        .await?;
    if record.owner_id != actor.actor_id
        || !actor.is_profile_allowed(profile.id)
        || !actor.is_target_allowed(&record.start.request.execution)
        || !record
            .start
            .request
            .allowed_actions
            .contains(&SessionAction::Terminate)
        || !profile.allowed_actions.contains(&SessionAction::Terminate)
    {
        return Err(ServerError::Forbidden);
    }
    Ok(record)
}

pub(super) async fn ending_children(
    server: &Gatehouse,
    actor: &Principal,
    root: SessionId,
    profile_id: gatehouse_wire::ProfileId,
) -> Result<Vec<SessionId>, ServerError> {
    let (_, profile): (_, Profile) = server.document("profiles", &profile_id.to_string()).await?;
    if !profile.allowed_actions.contains(&SessionAction::Terminate) {
        return Err(ServerError::Forbidden);
    }
    if let Some(row) = server.store.get("conversations", &root.to_string()).await? {
        let value: gatehouse_conversation::Conversation =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        if value.transition.is_some() {
            return Err(ServerError::Conflict);
        }
        if value.owner_id != actor.actor_id || value.profile_id != profile_id {
            return Err(ServerError::Forbidden);
        }
    }
    let mut ids = BTreeSet::from([root]);
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("session_conversations", after.as_deref(), 100)
            .await?;
        for row in page.documents {
            let conversation: SessionId =
                serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
            if conversation == root {
                ids.insert(row.id.parse().map_err(|_| ServerError::Unavailable)?);
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    let mut children = Vec::new();
    for id in ids {
        let Some(row) = server.store.get("sessions", &id.to_string()).await? else {
            continue;
        };
        let session: SessionRecord =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        if session.owner_id != actor.actor_id
            || session.start.request.profile_id != profile_id
            || !actor.is_target_allowed(&session.start.request.execution)
            || !session
                .start
                .request
                .allowed_actions
                .contains(&SessionAction::Terminate)
        {
            return Err(ServerError::Forbidden);
        }
        children.push(id);
    }
    Ok(children)
}
