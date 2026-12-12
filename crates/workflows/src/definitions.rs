use super::model::{Record, Run, decode, run_key};
pub(super) use super::model::{remove, workflow_record, write_workflow};
use crate::access::{workflow_access, workflow_launch_access};
use gatehouse_wire::{EnsureValid, RequestId};
use mochiba_state::{Gatehouse, Principal, ServerError, service::now};
use std::future::Future;
use wire_workflows::{SaveWorkflow, Workflow, WorkflowPage, WorkflowRun};

pub trait WorkflowDefinitions {
    fn save_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        input: SaveWorkflow,
    ) -> impl Future<Output = Result<Workflow, ServerError>> + Send;
    fn list_workflows(
        &self,
        actor: &Principal,
        after: Option<RequestId>,
        archived: bool,
    ) -> impl Future<Output = Result<WorkflowPage<Workflow>, ServerError>> + Send;
    fn workflow_runs(
        &self,
        actor: &Principal,
        id: RequestId,
        after: Option<RequestId>,
    ) -> impl Future<Output = Result<WorkflowPage<WorkflowRun>, ServerError>> + Send;
    fn archive_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        archived: bool,
    ) -> impl Future<Output = Result<Workflow, ServerError>> + Send;
    fn pause_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        paused: bool,
    ) -> impl Future<Output = Result<Workflow, ServerError>> + Send;
}

impl WorkflowDefinitions for Gatehouse {
    async fn save_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        input: SaveWorkflow,
    ) -> Result<Workflow, ServerError> {
        if id.ensure_valid().is_err() || !input.definition.is_valid() {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let key = format!("{}-{id}", actor.actor_id);
        let current = self.store.get("workflows", &key).await?;
        let revision = current.as_ref().map(|row| row.revision);
        let mut record = if let Some(row) = current {
            let previous: Record = decode(row)?;
            workflow_access(self, actor, &previous).await?;
            if previous.definition == input.definition {
                return Ok(previous.view(revision.ok_or(ServerError::Conflict)?));
            }
            if previous.is_archived || previous.active.is_some() {
                return Err(ServerError::Conflict);
            }
            previous
        } else {
            Record {
                id,
                grant: actor.clone(),
                definition: input.definition.clone(),
                is_archived: false,
                is_paused: false,
                next_at: input
                    .definition
                    .schedule
                    .as_ref()
                    .and_then(|s| s.first_run_at(now())),
                active: None,
                has_webhook: false,
            }
        };
        if input.revision != revision {
            return Err(ServerError::Conflict);
        }
        if record.definition.schedule != input.definition.schedule {
            record.next_at = input
                .definition
                .schedule
                .as_ref()
                .and_then(|s| s.first_run_at(now()));
        }
        record.definition = input.definition;
        record.grant = actor.clone();
        workflow_launch_access(self, actor, &record).await?;
        write_workflow(self, &record, revision, vec![]).await?;
        Ok(record.view(revision.unwrap_or(0) + 1))
    }

    async fn list_workflows(
        &self,
        actor: &Principal,
        after: Option<RequestId>,
        archived: bool,
    ) -> Result<WorkflowPage<Workflow>, ServerError> {
        let prefix = format!("{}-", actor.actor_id);
        let mut cursor = after.map(|id| format!("{prefix}{id}"));
        let mut items = Vec::new();
        loop {
            let page = self
                .store
                .list_prefix("workflows", &prefix, cursor.as_deref(), 25)
                .await?;
            for row in page.documents {
                let rev = row.revision;
                let record: Record = decode(row)?;
                if record.is_archived != archived {
                    continue;
                }
                match workflow_access(self, actor, &record).await {
                    Ok(_) => items.push(record.view(rev)),
                    Err(ServerError::Forbidden | ServerError::NotFound) => continue,
                    Err(e) => return Err(e),
                }
                if items.len() > 25 {
                    items.pop();
                    return Ok(WorkflowPage {
                        next: items.last().map(|x| x.id),
                        items,
                    });
                }
            }
            cursor = page.next;
            if cursor.is_none() {
                return Ok(WorkflowPage { items, next: None });
            }
        }
    }

    async fn workflow_runs(
        &self,
        actor: &Principal,
        id: RequestId,
        after: Option<RequestId>,
    ) -> Result<WorkflowPage<WorkflowRun>, ServerError> {
        let (_, record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        let prefix = format!("{}-", record.key());
        let cursor = after.map(|id| run_key(&record, id));
        let page = self
            .store
            .list_prefix_before("workflow_runs", &prefix, cursor.as_deref(), 25)
            .await?;
        let items: Vec<_> = page
            .documents
            .into_iter()
            .map(|r| decode::<Run>(r).map(|x| x.view))
            .collect::<Result<_, _>>()?;
        Ok(WorkflowPage {
            next: page.next.and_then(|_| items.last().map(|x| x.id)),
            items,
        })
    }

    async fn archive_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        archived: bool,
    ) -> Result<Workflow, ServerError> {
        let _guard = self.mutation.lock().await;
        let (doc, mut record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        if record.is_archived == archived {
            return Ok(record.view(doc.revision));
        }
        if record.active.is_some() {
            return Err(ServerError::Conflict);
        }
        record.is_archived = archived;
        record.is_paused = true;
        write_workflow(self, &record, Some(doc.revision), vec![]).await?;
        Ok(record.view(doc.revision + 1))
    }

    async fn pause_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        paused: bool,
    ) -> Result<Workflow, ServerError> {
        let _guard = self.mutation.lock().await;
        let (doc, mut record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        if record.is_paused == paused {
            return Ok(record.view(doc.revision));
        }
        if !paused && record.is_archived {
            return Err(ServerError::Conflict);
        }
        if !paused {
            workflow_launch_access(self, actor, &record).await?;
            let current_time = now();
            if record.next_at.is_some_and(|t| t <= current_time)
                && let Some(schedule) = record.definition.schedule.as_ref().filter(|s| s.is_cron())
            {
                record.next_at = schedule.first_run_at(current_time);
            }
        }
        record.is_paused = paused;
        write_workflow(self, &record, Some(doc.revision), vec![]).await?;
        Ok(record.view(doc.revision + 1))
    }
}
