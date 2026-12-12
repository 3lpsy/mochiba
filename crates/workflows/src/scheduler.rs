use super::model::{Job, Record, Run, decode, run_key};
use crate::{
    access::workflow_principal,
    definitions::write_workflow,
    dispatch::{dispatch_workflow_step, observe_workflow_step},
    lifecycle::cleanup_workflow,
    runs::{begin_workflow_run, finish_workflow_run},
    targets::prepare_workflow_session,
};
use gatehouse_store::Document;
use gatehouse_wire::RequestId;
use mochiba_state::{Gatehouse, ServerError, service::now};
use std::{future::Future, time::Duration};
use wire_workflows::WorkflowStatus;

pub trait WorkflowScheduler {
    fn run_workflow_scheduler(
        &self,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn advance_workflow(&self, job: Job) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkflowScheduler for Gatehouse {
    async fn run_workflow_scheduler(
        &self,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), ServerError> {
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {_=stop.changed()=>return Ok(()),_=tick.tick()=>{}}
            for kind in ["workflow_jobs", "workflow_cleanup"] {
                if kind == "workflow_jobs" && !self.is_workflow_enabled {
                    continue;
                }
                let mut after = None;
                loop {
                    let page = match self.store.list_page(kind, after.as_deref(), 25).await {
                        Ok(p) => p,
                        Err(e) => {
                            tracing::warn!(target: "gatehouse_server::workflows::scheduler", error=%e,"workflow queue read failed");
                            break;
                        }
                    };
                    for row in page.documents {
                        if *stop.borrow() {
                            return Ok(());
                        }
                        let result = if kind == "workflow_jobs" {
                            match decode(row) {
                                Ok(job) => {
                                    gatehouse_trace_context::operation_result(
                                        gatehouse_trace_context::Operation::WorkflowAdvance,
                                        self.advance_workflow(job),
                                    )
                                    .await
                                }
                                Err(err) => Err(err),
                            }
                        } else {
                            gatehouse_trace_context::operation_result(
                                gatehouse_trace_context::Operation::WorkflowCleanup,
                                cleanup_workflow(self, row),
                            )
                            .await
                        };
                        if let Err(e) = result
                            && !matches!(e, ServerError::Conflict | ServerError::NotFound)
                        {
                            tracing::debug!(target: "gatehouse_server::workflows::scheduler", error=%e,"workflow work deferred");
                        }
                    }
                    after = page.next;
                    if after.is_none() {
                        break;
                    }
                }
            }
        }
    }
    async fn advance_workflow(&self, job: Job) -> Result<(), ServerError> {
        let guard = self.mutation.lock().await;
        let key = format!("{}-{}", job.owner, job.workflow);
        let (doc, record): (_, Record) = self.document("workflows", &key).await?;
        let Some(active) = record.active else {
            if record.is_paused || record.next_at.is_none_or(|due| due > now()) {
                return Ok(());
            }
            match workflow_principal(self, &record, None).await {
                Ok(grant) => {
                    begin_workflow_run(self, doc, record, RequestId::new(), grant, true).await?;
                }
                Err(ServerError::Forbidden | ServerError::NotFound) => {
                    let mut paused = record;
                    paused.is_paused = true;
                    write_workflow(self, &paused, Some(doc.revision), vec![]).await?;
                }
                Err(err) => return Err(err),
            }
            return Ok(());
        };
        let (run_doc, mut run): (_, Run) = self
            .document("workflow_runs", &run_key(&record, active))
            .await?;
        let actor = match workflow_principal(self, &record, Some(&run)).await {
            Ok(p) => p,
            Err(ServerError::Forbidden | ServerError::NotFound) => {
                finish_workflow_run(
                    self,
                    &doc,
                    record,
                    &run_doc,
                    run,
                    WorkflowStatus::Failed,
                    "Current permissions do not allow this workflow.",
                )
                .await?;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if now().saturating_sub(run.view.started_at) > 7 * 86400 {
            finish_workflow_run(
                self,
                &doc,
                record,
                &run_doc,
                run,
                WorkflowStatus::Failed,
                "Run expired after seven days.",
            )
            .await?;
            return Ok(());
        }
        if let Some(command) = run.command {
            return observe_workflow_step(self, &actor, &doc, record, &run_doc, run, command).await;
        }
        if record.is_paused {
            return Ok(());
        }
        if !run.is_prepared {
            // A cancellation leaves cleanup queued past this bounded admission attempt.
            drop(guard);
            let prepared = tokio::time::timeout(
                Duration::from_secs(30),
                prepare_workflow_session(self, &actor, &record, &run),
            )
            .await
            .map_err(|_| ServerError::Unavailable)?;
            let _guard = self.mutation.lock().await;
            let (doc, current): (_, Record) = self.document("workflows", &key).await?;
            if current.active != Some(active) {
                return Ok(());
            }
            match prepared {
                Ok(true) => {
                    run.is_prepared = true;
                    self.save("workflow_runs", &run_doc.id, Some(run_doc.revision), &run)
                        .await?;
                }
                Ok(false) => {}
                Err(e) => {
                    finish_or_retry(self, &doc, current, &run_doc, run, e).await?;
                }
            }
            return Ok(());
        }
        let result =
            dispatch_workflow_step(self, &actor, &doc, record.clone(), run_doc.clone(), run).await;
        if let Err(e) = result {
            let (latest, run): (_, Run) = self.document("workflow_runs", &run_doc.id).await?;
            finish_or_retry(self, &doc, record, &latest, run, e).await?;
        }
        Ok(())
    }
}
async fn finish_or_retry(
    server: &Gatehouse,
    doc: &Document,
    record: Record,
    run_doc: &Document,
    run: Run,
    error: ServerError,
) -> Result<(), ServerError> {
    let reason = match error {
        ServerError::Forbidden | ServerError::Unauthenticated => "Run permissions changed.",
        ServerError::NotFound
        | ServerError::Invalid
        | ServerError::PayloadTooLarge
        | ServerError::RuntimeUnavailable
        | ServerError::Unsupported => "The selected runtime or workspace is unavailable.",
        ServerError::Unavailable
        | ServerError::Conflict
        | ServerError::UsernameTaken
        | ServerError::AssetRefreshFailed
        | ServerError::TooManyRequests
        | ServerError::RateLimited => {
            return Err(error);
        }
    };
    finish_workflow_run(
        server,
        doc,
        record,
        run_doc,
        run,
        WorkflowStatus::Failed,
        reason,
    )
    .await?;
    Ok(())
}
