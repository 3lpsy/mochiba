use gatehouse_goal::GoalStatus;
use gatehouse_wire::{CommandEnvelope, RequestId, SessionAction};
use mochiba_accounts::User;
use mochiba_conversations::{ConversationCheckpointsRecords as _, ConversationIdle as _};
use mochiba_goal_store::{GoalRecord, GoalRecords as _};
use mochiba_providers::ProviderLaunch as _;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord, now};
use mochiba_workspaces::WorkspaceBindings as _;

pub(super) async fn ensure_goal_command(
    server: &Gatehouse,
    actor: &Principal,
    envelope: &CommandEnvelope,
    id: RequestId,
) -> Result<(), ServerError> {
    let (_, goal) = server
        .goal_record(envelope.session_id)
        .await?
        .ok_or(ServerError::Conflict)?;
    if goal.grant.actor_id != actor.actor_id
        || goal.view.request.id != id
        || goal.view.status != GoalStatus::Active
        || goal.view.expires_at <= now()
        || goal
            .pending
            .as_ref()
            .is_none_or(|pending| pending.command != envelope.command_id)
    {
        return Err(ServerError::Conflict);
    }
    let session = goal_grants(server, &goal).await?;
    if session.status != "ready" {
        return Err(ServerError::Conflict);
    }
    server.ensure_turns_settled(actor, session.id).await
}

pub(super) async fn goal_grants(
    server: &Gatehouse,
    goal: &GoalRecord,
) -> Result<SessionRecord, ServerError> {
    let actor = &goal.grant;
    let (_, user): (_, User) = server
        .document("users", &actor.actor_id.to_string())
        .await?;
    let session = server
        .checkpoint_access(actor, goal.view.session_id, SessionAction::SendInput)
        .await?;
    if (actor.is_admin && !user.principal.is_admin)
        || !user.enabled
        || user.auth_epoch != goal.epoch
        || !user
            .principal
            .is_profile_allowed(session.start.request.profile_id)
        || !user
            .principal
            .is_target_allowed(&session.start.request.execution)
    {
        return Err(ServerError::Forbidden);
    }
    server
        .ensure_session_workspace_runtime_access(actor, &session)
        .await?;
    let (_, machine): (_, mochiba_state::Machine) =
        server.document("machines", &session.machine_id).await?;
    if machine.is_revoked || machine.is_draining || machine.expires_at <= now() {
        return Err(ServerError::Forbidden);
    }
    if let Some(row) = server
        .store
        .get("session_providers", &session.id.to_string())
        .await?
    {
        let binding: mochiba_providers::SessionProvider =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        server
            .resolve_provider_start(actor, session.start.clone(), &binding.account_id)
            .await?;
    }
    for request in session
        .profile_credential_requests
        .iter()
        .chain(&session.credential_requests)
    {
        server
            .vault()?
            .get_usable(
                gatehouse_vault::Access {
                    actor_id: actor.actor_id,
                    is_admin: actor.is_admin && user.principal.is_admin,
                },
                &request.credential_id,
            )
            .await?;
    }
    Ok(session)
}
