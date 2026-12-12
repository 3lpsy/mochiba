use super::{
    access::restricted,
    model::{Record, Run, run_key},
};
use crate::{
    access::{workflow_access, workflow_launch_access},
    definitions::{workflow_record, write_workflow},
};
use gatehouse_store::Document;
use gatehouse_wire::{EnsureValid, RequestId};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{change, now},
};
use std::future::Future;
use wire_workflows::{WorkflowRun, WorkflowStatus, WorkflowTarget, WorkflowTrigger};

pub trait WorkflowRuns {
    fn manual_workflow_run(
        &self,
        actor: &Principal,
        id: RequestId,
        run_id: RequestId,
    ) -> impl Future<Output = Result<WorkflowRun, ServerError>> + Send;
    fn cancel_workflow_run(
        &self,
        actor: &Principal,
        id: RequestId,
        run_id: RequestId,
    ) -> impl Future<Output = Result<WorkflowRun, ServerError>> + Send;
}

impl WorkflowRuns for Gatehouse {
    async fn manual_workflow_run(
        &self,
        actor: &Principal,
        id: RequestId,
        run_id: RequestId,
    ) -> Result<WorkflowRun, ServerError> {
        run_id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (doc, record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        if let Some(run) = self
            .store
            .get("workflow_runs", &run_key(&record, run_id))
            .await?
        {
            return Ok(super::model::decode::<Run>(run)?.view);
        }
        let grant = restricted(actor, &record.grant)?;
        workflow_launch_access(self, &grant, &record).await?;
        begin_workflow_run(self, doc, record, run_id, grant, false).await
    }
    async fn cancel_workflow_run(
        &self,
        actor: &Principal,
        id: RequestId,
        run_id: RequestId,
    ) -> Result<WorkflowRun, ServerError> {
        let _guard = self.mutation.lock().await;
        let (doc, record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        let (run_doc, run): (_, Run) = self
            .document("workflow_runs", &run_key(&record, run_id))
            .await?;
        if run.view.status.is_terminal() {
            return Ok(run.view);
        }
        finish_workflow_run(
            self,
            &doc,
            record,
            &run_doc,
            run,
            WorkflowStatus::Canceled,
            "Remaining steps canceled.",
        )
        .await
    }
}
pub(super) async fn begin_workflow_run(
    server: &Gatehouse,
    doc: Document,
    mut record: Record,
    id: RequestId,
    grant: Principal,
    scheduled: bool,
) -> Result<WorkflowRun, ServerError> {
    if record.active.is_some() || record.is_paused {
        return Err(ServerError::Conflict);
    }
    if scheduled {
        let due = record.next_at.ok_or(ServerError::Conflict)?;
        record.next_at = record
            .definition
            .schedule
            .as_ref()
            .and_then(|s| s.next_after(due, now()));
    }
    record.active = Some(id);
    let trigger = if scheduled {
        WorkflowTrigger::Scheduled
    } else {
        WorkflowTrigger::Manual
    };
    let steps = record.definition.steps.clone();
    let run = Run::start(&record, id, grant, now(), steps, trigger);
    let new = change("workflow_runs", &run_key(&record, id), None, &run)?;
    write_workflow(server, &record, Some(doc.revision), vec![new]).await?;
    Ok(run.view)
}

pub(super) struct WebhookRunLaunch {
    pub id: RequestId,
    pub grant: Principal,
    pub steps: Vec<String>,
    pub trigger: WorkflowTrigger,
    pub extra_changes: Vec<gatehouse_store::Change>,
}

pub(super) async fn begin_webhook_workflow_run(
    server: &Gatehouse,
    doc: Document,
    mut record: Record,
    mut launch: WebhookRunLaunch,
) -> Result<WorkflowRun, ServerError> {
    if record.active.is_some() || record.is_paused || record.is_archived {
        return Err(ServerError::Conflict);
    }
    record.active = Some(launch.id);
    let run = Run::start(
        &record,
        launch.id,
        launch.grant,
        now(),
        launch.steps,
        launch.trigger,
    );
    launch.extra_changes.push(change(
        "workflow_runs",
        &run_key(&record, launch.id),
        None,
        &run,
    )?);
    write_workflow(server, &record, Some(doc.revision), launch.extra_changes).await?;
    Ok(run.view)
}

pub(super) async fn finish_workflow_run(
    server: &Gatehouse,
    doc: &Document,
    mut record: Record,
    run_doc: &Document,
    mut run: Run,
    status: WorkflowStatus,
    reason: &str,
) -> Result<WorkflowRun, ServerError> {
    if record.active != Some(run.view.id) {
        return Err(ServerError::Conflict);
    }
    run.view.status = status;
    run.view.detail = Some(reason.into());
    run.view.finished_at = Some(now());
    record.active = None;
    let mut changes = vec![change(
        "workflow_runs",
        &run_doc.id,
        Some(run_doc.revision),
        &run,
    )?];
    if record.definition.target != WorkflowTarget::Thread {
        let cleanup = super::lifecycle::Cleanup {
            after: now() + 35,
            grant: run.grant.clone(),
            owner: record.grant.actor_id,
            session: run.view.session,
            is_template: matches!(
                record.definition.target,
                WorkflowTarget::WorkerTemplate { .. }
            ),
        };
        changes.push(change(
            "workflow_cleanup",
            &run.view.session.to_string(),
            None,
            &cleanup,
        )?);
    }
    write_workflow(server, &record, Some(doc.revision), changes).await?;
    Ok(run.view)
}
