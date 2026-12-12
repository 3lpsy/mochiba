use gatehouse_goal::{GoalStatus, ThreadGoal};
use gatehouse_store::{Change, Document};
use gatehouse_wire::{CommandId, SessionId, TurnId};
use mochiba_state::{Gatehouse, Principal, ServerError, service::change};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize, Clone)]
pub struct GoalRecord {
    pub view: ThreadGoal,
    pub grant: Principal,
    pub epoch: u64,
    pub pending: Option<PendingTurn>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct PendingTurn {
    pub command: CommandId,
    pub turn: TurnId,
    pub after: u64,
    pub tail: String,
}

pub trait GoalRecords {
    fn goal_record(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<Option<(Document, GoalRecord)>, ServerError>> + Send;
    fn persist_goal(
        &self,
        state: &GoalRecord,
        revision: Option<u64>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn reverted_goal_changes(
        &self,
        old: SessionId,
        new: SessionId,
    ) -> impl Future<Output = Result<Vec<Change>, ServerError>> + Send;
}

impl GoalRecords for Gatehouse {
    async fn goal_record(
        &self,
        session: SessionId,
    ) -> Result<Option<(Document, GoalRecord)>, ServerError> {
        self.store
            .get("thread_goals", &session.to_string())
            .await?
            .map(|doc| {
                serde_json::from_value(doc.value.clone())
                    .map(|value| (doc, value))
                    .map_err(|_| ServerError::Unavailable)
            })
            .transpose()
    }
    async fn persist_goal(
        &self,
        state: &GoalRecord,
        revision: Option<u64>,
    ) -> Result<(), ServerError> {
        let id = state.view.session_id.to_string();
        let job = self.store.get("goal_jobs", &id).await?;
        let mut changes = vec![change("thread_goals", &id, revision, state)?];
        if state.view.status == GoalStatus::Active && job.is_none() {
            changes.push(change("goal_jobs", &id, None, &state.view.session_id)?);
        }
        if state.view.status != GoalStatus::Active
            && let Some(job) = job
        {
            changes.push(Change {
                kind: "goal_jobs".into(),
                id: id.clone(),
                expected_revision: Some(job.revision),
                value: None,
            });
        }
        let history_id = format!("{}-{}", state.view.session_id, state.view.request.id);
        let previous = self.store.get("goal_history", &history_id).await?;
        if previous
            .as_ref()
            .is_none_or(|doc| doc.value != serde_json::to_value(&state.view).unwrap_or_default())
        {
            changes.push(change(
                "goal_history",
                &history_id,
                previous.map(|row| row.revision),
                &state.view,
            )?);
        }
        self.store.apply(changes).await?;
        Ok(())
    }
    async fn reverted_goal_changes(
        &self,
        old: SessionId,
        new: SessionId,
    ) -> Result<Vec<Change>, ServerError> {
        let Some((doc, mut state)) = self.goal_record(old).await? else {
            return Ok(Vec::new());
        };
        if !state.view.status.is_open() {
            return Ok(Vec::new());
        }
        state.view.status = GoalStatus::Paused;
        state.pending = None;
        state.view.detail =
            Some("The thread was reverted. Resume the goal on its replacement worker.".into());
        let mut changes = vec![change(
            "thread_goals",
            &old.to_string(),
            Some(doc.revision),
            &state,
        )?];
        if let Some(job) = self.store.get("goal_jobs", &old.to_string()).await? {
            changes.push(Change {
                kind: "goal_jobs".into(),
                id: old.to_string(),
                expected_revision: Some(job.revision),
                value: None,
            });
        }
        state.view.session_id = new;
        changes.push(change("thread_goals", &new.to_string(), None, &state)?);
        Ok(changes)
    }
}
