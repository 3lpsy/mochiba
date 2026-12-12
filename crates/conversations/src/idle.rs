use crate::checkpoints::workspace::ensure_checkpoint_ready;
use gatehouse_conversation::Conversation;
use gatehouse_wire::{ExecutionTarget, SessionAction, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError, now};
use std::future::Future;

pub trait ConversationIdle {
    fn ensure_turns_settled(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ConversationIdle for Gatehouse {
    async fn ensure_turns_settled(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<(), ServerError> {
        self.session(actor, &session.to_string()).await?;
        if self.store.has_pending_turn(session).await? {
            return Err(ServerError::Conflict);
        }
        Ok(())
    }
}

pub(super) async fn ensure_switch_idle(
    server: &Gatehouse,
    actor: &Principal,
    conversation: &Conversation,
) -> Result<(), ServerError> {
    server.ensure_session_not_ending(conversation.id).await?;
    ensure_checkpoint_ready(server, conversation.active_session_id).await?;
    if server
        .store
        .get(
            "pending_session_controls",
            &conversation.active_session_id.to_string(),
        )
        .await?
        .is_some()
    {
        return Err(ServerError::Conflict);
    }
    if conversation.transition.is_some() {
        return Err(ServerError::Conflict);
    }
    let session = server
        .session(actor, &conversation.active_session_id.to_string())
        .await?
        .value;
    let (_, profile): (_, Profile) = server
        .document("profiles", &conversation.profile_id.to_string())
        .await?;
    if !profile.enabled
        || !actor.is_profile_allowed(profile.id)
        || !actor.is_target_allowed(&session.start.request.execution)
        || !profile.allowed_actions.contains(&SessionAction::Start)
        || !profile
            .allowed_actions
            .contains(&SessionAction::CreateFiles)
        || !session
            .start
            .request
            .allowed_actions
            .contains(&SessionAction::CreateFiles)
    {
        return Err(ServerError::Forbidden);
    }
    if !matches!(
        session.start.request.execution,
        ExecutionTarget::Local { .. } | ExecutionTarget::Firemage
    ) || session.status != "ready"
    {
        return Err(ServerError::Conflict);
    }
    let (_, machine): (_, Machine) = server
        .document("machines", &conversation.machine_id)
        .await?;
    if machine.is_revoked
        || machine.is_draining
        || machine.last_heartbeat + 60 < now()
        || machine.next_assignment != machine.acknowledged_assignment
    {
        return Err(ServerError::Conflict);
    }
    Ok(())
}
