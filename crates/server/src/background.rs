use mochiba_agent_tools_store::AgentToolTokens;
use mochiba_delegations::DelegationJobs;
use mochiba_filesystem::FilesystemChunkCompaction as _;
use mochiba_followups::FollowupScheduler;
use mochiba_goals::GoalDispatch;
use mochiba_notification_delivery::NotificationWorker;
use mochiba_session_attachments::SessionAttachments as _;
use mochiba_state::{Gatehouse, ServerError};
use mochiba_workers::WorkerReconcile;
use mochiba_workflows::{WorkflowScheduler, WorkflowWebhookSweep};
use std::time::Duration;
use tokio::{sync::watch, task::JoinSet};

/// Both server entry points run the same durable workers and drain them on shutdown.
pub async fn run_background(
    server: &Gatehouse,
    shutdown: watch::Receiver<bool>,
) -> Result<(), ServerError> {
    let mut tasks = JoinSet::new();
    let workflows = server.clone();
    let stop = shutdown.clone();
    tasks.spawn(async move { Box::pin(workflows.run_workflow_scheduler(stop)).await });
    let delegations = server.clone();
    let stop = shutdown.clone();
    tasks.spawn(async move { delegations.run_delegation_jobs(stop).await });
    let goals = server.clone();
    let stop = shutdown.clone();
    tasks.spawn(async move { goals.run_goal_scheduler(stop).await });
    let followups = server.clone();
    let stop = shutdown.clone();
    tasks.spawn(async move { followups.run_followups(stop).await });
    let notifications = server.clone();
    let stop = shutdown.clone();
    tasks.spawn(async move { notifications.run_notifications(stop).await });
    if let Some(vault) = server.vault.clone() {
        let mut stop = shutdown.clone();
        tasks.spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(300));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        if let Err(error) = sweep("vault_leases", vault.sweep_expired_leases()).await {
                            tracing::warn!(target: "gatehouse_server::vault", %error, "expired lease sweep failed");
                        }
                    }
                    _ = stop.changed() => {
                        if *stop.borrow() {
                            return Ok(());
                        }
                    }
                }
            }
        });
    }
    let tool_sweep = server.clone();
    let mut tool_stop = shutdown.clone();
    tasks.spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_mins(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if let Err(error) = sweep("agent_tool_tokens", tool_sweep.sweep_expired_agent_tool_tokens()).await {
                        tracing::warn!(target: "gatehouse_server::agent_tools", %error, "expired agent tool token sweep failed");
                    }
                }
                _ = tool_stop.changed() => {
                    if *tool_stop.borrow() {
                        return Ok(());
                    }
                }
            }
        }
    });
    let sweeper = server.clone();
    let stop_sweeper = shutdown.clone();
    tasks.spawn(async move { run_periodic_sweeper(sweeper, stop_sweeper).await });
    let controller = server.clone();
    let mut stop = shutdown;
    tasks.spawn(async move {
        controller.run_worker_controller(&mut stop).await;
        Ok(())
    });
    while let Some(result) = tasks.join_next().await {
        result.map_err(|_| ServerError::Unavailable)??;
    }
    Ok(())
}

async fn run_periodic_sweeper(
    sweeper: Gatehouse,
    mut stop: watch::Receiver<bool>,
) -> Result<(), ServerError> {
    let mut tick = tokio::time::interval(Duration::from_mins(5));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = tick.tick() => sweep_once(&sweeper).await,
            _ = stop.changed() => {
                if *stop.borrow() {
                    return Ok(());
                }
            }
        }
    }
}

/// One pass of the five-minute sweeps, each its own unit; a failure is said and the others still run.
async fn sweep_once(sweeper: &Gatehouse) {
    if let Err(error) = sweep(
        "attachments",
        sweeper.sweep_attachments(Duration::from_hours(1), Duration::from_hours(24)),
    )
    .await
    {
        tracing::warn!(target: "gatehouse_server::attachments", %error, "attachment sweep failed");
    }
    if let Err(error) = sweep(
        "read_chunks",
        sweeper.sweep_abandoned_read_chunks(Duration::from_mins(5)),
    )
    .await
    {
        tracing::warn!(target: "gatehouse_server::filesystem", %error, "abandoned read chunk sweep failed");
    }
    if let Err(error) = sweep("workflow_webhooks", sweeper.sweep_workflow_webhooks()).await {
        tracing::warn!(target: "gatehouse_server::workflows", %error, "workflow webhook sweep failed");
    }
}

/// One `worker.sweep` unit, named by its job.
async fn sweep<T, E: std::fmt::Display>(
    job: &'static str,
    pass: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, E> {
    gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::WorkerSweep)
        .with_job(job)
        .run_result(pass)
        .await
}
