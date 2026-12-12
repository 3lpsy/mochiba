use crate::dispatch::stop_goal;
use gatehouse_goal::GoalStatus;
use gatehouse_wire::{CommandDelivery, HarnessEvent};
use mochiba_goal_store::{GoalRecord, GoalRecords as _, PendingTurn};
use mochiba_sessions::{SessionCommandDelivery as _, SessionEvents as _};
use mochiba_state::{Gatehouse, ServerError};

pub(super) async fn observe_goal_turn(
    server: &Gatehouse,
    mut goal: GoalRecord,
    revision: u64,
    mut pending: PendingTurn,
) -> Result<(), ServerError> {
    let session = goal.view.session_id;
    if matches!(
        server
            .command_delivery(&goal.grant, session, pending.command)
            .await?,
        CommandDelivery::Rejected { .. }
    ) {
        return stop_goal(
            server,
            goal,
            revision,
            GoalStatus::Blocked,
            Some("The worker rejected the turn."),
        )
        .await;
    }
    let page = server
        .session_events(&goal.grant, &session.to_string(), pending.after)
        .await?;
    if page.is_empty() {
        return Ok(());
    }
    for event in page {
        pending.after = event.sequence;
        match event.event {
            HarnessEvent::TextDelta { turn_id, text } if turn_id == pending.turn => {
                pending.tail.push_str(&text);
                let mut trim = pending.tail.len().saturating_sub(256);
                while !pending.tail.is_char_boundary(trim) {
                    trim += 1;
                }
                pending.tail.drain(..trim);
            }
            HarnessEvent::TurnCompleted {
                turn_id,
                is_success,
                summary,
            } if turn_id == pending.turn => {
                let marker = goal.view.request.completion_marker();
                let reached = [Some(pending.tail.as_str()), summary.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|s| s.trim_end().lines().last() == Some(marker.as_str()));
                goal.pending = None;
                if !is_success {
                    return stop_goal(
                        server,
                        goal,
                        revision,
                        GoalStatus::Blocked,
                        Some("The goal turn failed."),
                    )
                    .await;
                }
                if reached {
                    return stop_goal(server, goal, revision, GoalStatus::Completed, None).await;
                }
                if goal.view.turns >= goal.view.request.max_turns {
                    return stop_goal(server, goal, revision, GoalStatus::TurnLimit, None).await;
                }
                return server.persist_goal(&goal, Some(revision)).await;
            }
            _ => {}
        }
    }
    goal.pending = Some(pending);
    server.persist_goal(&goal, Some(revision)).await
}
