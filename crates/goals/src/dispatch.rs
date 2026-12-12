use crate::{command::command_for_goal, grants::goal_grants, progress::observe_goal_turn};
use gatehouse_goal::GoalStatus;
use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand, SessionId, TurnId};
use mochiba_conversations::ConversationCheckpointsRetire as _;
use mochiba_goal_store::{GoalRecord, GoalRecords as _, PendingTurn};
use mochiba_state::{Gatehouse, ServerError, service::now};
use std::future::Future;

pub trait GoalDispatch {
    fn run_goal_scheduler(
        &self,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn advance_goal(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl GoalDispatch for Gatehouse {
    async fn run_goal_scheduler(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), ServerError> {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
        loop {
            tokio::select! { _=shutdown.changed()=>return Ok(()), _=interval.tick()=>{}}
            if let Err(error) = self.retire_reverted_workers().await {
                tracing::warn!(target: "gatehouse_server::goals::dispatch", %error,"worker cleanup deferred");
            }
            let mut after = None;
            loop {
                match self
                    .store
                    .list_page("goal_jobs", after.as_deref(), 32)
                    .await
                {
                    Ok(page) => {
                        for doc in page.documents {
                            if *shutdown.borrow() {
                                return Ok(());
                            }
                            if let Ok(id) = doc.id.parse::<gatehouse_wire::SessionId>()
                                && let Err(error) = gatehouse_trace_context::Unit::new(
                                    gatehouse_trace_context::Operation::GoalAdvance,
                                )
                                .with_session(&id.to_string())
                                .run_result(self.advance_goal(id))
                                .await
                                && !matches!(error, ServerError::Conflict | ServerError::NotFound)
                            {
                                tracing::warn!(target: "gatehouse_server::goals::dispatch", session_id=%id,error=%error,"goal update deferred");
                            }
                        }
                        after = page.next;
                        if after.is_none() {
                            break;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(target: "gatehouse_server::goals::dispatch", %error,"could not read goal queue");
                        break;
                    }
                }
            }
        }
    }
    async fn advance_goal(&self, session: SessionId) -> Result<(), ServerError> {
        let Some((doc, mut goal)) = self.goal_record(session).await? else {
            return Ok(());
        };
        if goal.view.status != GoalStatus::Active {
            return Ok(());
        }
        if goal.view.expires_at <= now() {
            return stop_goal(self, goal, doc.revision, GoalStatus::Expired, None).await;
        }
        let record = match goal_grants(self, &goal).await {
            Ok(record) => record,
            Err(
                ServerError::Forbidden
                | ServerError::Unauthenticated
                | ServerError::NotFound
                | ServerError::Conflict,
            ) => {
                return stop_goal(
                    self,
                    goal,
                    doc.revision,
                    GoalStatus::Blocked,
                    Some("Session permissions or credentials are unavailable."),
                )
                .await;
            }
            Err(error) => return Err(error),
        };
        if !matches!(
            record.status.as_str(),
            "ready" | "running" | "waiting_for_approval" | "starting"
        ) {
            return stop_goal(
                self,
                goal,
                doc.revision,
                GoalStatus::Blocked,
                Some("The worker is unavailable."),
            )
            .await;
        }
        if let Some(pending) = goal.pending.clone() {
            if self
                .store
                .get("commands", &pending.command.to_string())
                .await?
                .is_some()
            {
                return observe_goal_turn(self, goal, doc.revision, pending).await;
            }
            let marker = goal.view.request.completion_marker();
            let prompt = format!(
                "Goal: {}\nCompletion condition: {}\nWork toward the condition and report the evidence for this turn. When the condition is satisfied, end your response with this exact line:\n{marker}",
                goal.view.request.objective, goal.view.request.condition
            );
            let envelope = CommandEnvelope {
                session_id: session,
                actor_id: goal.grant.actor_id,
                command_id: pending.command,
                command: HarnessCommand::SendMessage {
                    turn_id: pending.turn,
                    text: prompt,
                },
            };
            if record.status == "ready" {
                command_for_goal(self, &goal.grant, envelope, goal.view.request.id).await?;
            }
            return Ok(());
        }
        if goal.view.turns >= goal.view.request.max_turns {
            return stop_goal(self, goal, doc.revision, GoalStatus::TurnLimit, None).await;
        }
        if record.status != "ready" {
            return Ok(());
        }
        goal.pending = Some(PendingTurn {
            command: CommandId::new(),
            turn: TurnId::new(),
            after: record.last_sequence,
            tail: String::new(),
        });
        goal.view.turns += 1;
        self.persist_goal(&goal, Some(doc.revision)).await
    }
}
pub(super) async fn stop_goal(
    server: &Gatehouse,
    mut goal: GoalRecord,
    revision: u64,
    status: GoalStatus,
    reason: Option<&str>,
) -> Result<(), ServerError> {
    goal.view.status = status;
    goal.view.detail = reason.map(str::to_owned);
    server.persist_goal(&goal, Some(revision)).await
}
