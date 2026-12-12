use gatehouse_goal::{GoalAction, GoalControl, GoalStatus, StartGoal, ThreadGoal};
use gatehouse_wire::{SessionAction, SessionId};
use mochiba_accounts::User;
use mochiba_conversations::{
    ConversationCheckpointsRecords as _, ConversationCommands as _, ConversationIdle as _,
};
use mochiba_goal_store::{GoalRecord, GoalRecords as _};
use mochiba_state::{Gatehouse, Principal, ServerError, service::now};
use mochiba_workspaces::WorkspaceBindings as _;
use std::future::Future;

pub trait GoalRecords {
    fn thread_goal(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<Option<ThreadGoal>, ServerError>> + Send;
    fn start_goal(
        &self,
        actor: &Principal,
        session: SessionId,
        request: StartGoal,
    ) -> impl Future<Output = Result<ThreadGoal, ServerError>> + Send;
    fn control_goal(
        &self,
        actor: &Principal,
        session: SessionId,
        control: GoalControl,
    ) -> impl Future<Output = Result<ThreadGoal, ServerError>> + Send;
}

impl GoalRecords for Gatehouse {
    async fn thread_goal(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<Option<ThreadGoal>, ServerError> {
        self.checkpoint_access(actor, session, SessionAction::Observe)
            .await?;
        Ok(self.goal_record(session).await?.map(|(_, row)| row.view))
    }
    async fn start_goal(
        &self,
        actor: &Principal,
        session: SessionId,
        request: StartGoal,
    ) -> Result<ThreadGoal, ServerError> {
        if !request.is_valid() {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let record = self
            .checkpoint_access(actor, session, SessionAction::SendInput)
            .await?;
        self.ensure_active_child(session).await?;
        self.ensure_session_workspace_runtime_access(actor, &record)
            .await?;
        if record.status != "ready" {
            return Err(ServerError::Conflict);
        }
        self.ensure_turns_settled(actor, session).await?;
        let prior = self.goal_record(session).await?;
        if let Some((_, value)) = &prior {
            if value.view.request == request {
                return Ok(value.view.clone());
            }
            if value.view.status.is_open() || value.view.request.id == request.id {
                return Err(ServerError::Conflict);
            }
        }
        if record
            .start
            .request
            .options
            .max_turns
            .is_some_and(|max| u32::from(request.max_turns) > max)
        {
            return Err(ServerError::Invalid);
        }
        let (_, user): (_, User) = self.document("users", &actor.actor_id.to_string()).await?;
        if !user.enabled {
            return Err(ServerError::Forbidden);
        }
        let view = ThreadGoal {
            session_id: session,
            expires_at: now() + u64::from(request.max_minutes) * 60,
            request,
            status: GoalStatus::Active,
            turns: 0,
            detail: None,
        };
        let state = GoalRecord {
            view: view.clone(),
            grant: actor.clone(),
            epoch: user.auth_epoch,
            pending: None,
        };
        self.persist_goal(&state, prior.map(|(doc, _)| doc.revision))
            .await?;
        Ok(view)
    }
    async fn control_goal(
        &self,
        actor: &Principal,
        session: SessionId,
        control: GoalControl,
    ) -> Result<ThreadGoal, ServerError> {
        let _guard = self.mutation.lock().await;
        self.checkpoint_access(actor, session, SessionAction::Observe)
            .await?;
        let (doc, mut state) = self
            .goal_record(session)
            .await?
            .ok_or(ServerError::NotFound)?;
        if state.view.request.id != control.id {
            return Err(ServerError::Conflict);
        }
        let status = match control.action {
            GoalAction::Pause => GoalStatus::Paused,
            GoalAction::Resume => {
                self.checkpoint_access(actor, session, SessionAction::SendInput)
                    .await?;
                if state.view.expires_at <= now() {
                    return Err(ServerError::Conflict);
                }
                GoalStatus::Active
            }
            GoalAction::Complete => GoalStatus::Completed,
            GoalAction::Cancel => GoalStatus::Canceled,
        };
        if state.view.status == status {
            return Ok(state.view);
        }
        if !state.view.status.is_open() {
            return Err(ServerError::Conflict);
        }
        state.view.status = status;
        self.persist_goal(&state, Some(doc.revision)).await?;
        Ok(state.view)
    }
}
