use super::model::{Record, decode, remove, workflow_record};
use crate::webhook::{StoredWebhook, WEBHOOK_KIND};
use gatehouse_wire::{EnsureValid, RequestId};
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;
use wire_workflows::Workflow;

/// Reads and deletes one of the caller's own workflows by id; records are keyed by owner.
pub trait WorkflowRecords {
    fn workflow(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> impl Future<Output = Result<Workflow, ServerError>> + Send;
    /// Run history stays readable only through a workflow of the same id, so it is kept.
    fn delete_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        expected_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkflowRecords for Gatehouse {
    async fn workflow(&self, actor: &Principal, id: RequestId) -> Result<Workflow, ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let (document, record): (_, Record) = workflow_record(self, actor, id).await?;
        Ok(record.view(document.revision))
    }

    async fn delete_workflow(
        &self,
        actor: &Principal,
        id: RequestId,
        expected_revision: u64,
    ) -> Result<(), ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (document, record): (_, Record) = workflow_record(self, actor, id).await?;
        if document.revision != expected_revision || record.active.is_some() {
            return Err(ServerError::Conflict);
        }
        let key = record.key();
        let mut changes = vec![remove(document)];
        if let Some(job) = self.store.get("workflow_jobs", &key).await? {
            changes.push(remove(job));
        }
        // The webhook secret dies with the workflow, so a re-created id never inherits it.
        if let Some(webhook) = self.store.get(WEBHOOK_KIND, &id.to_string()).await? {
            let stored: StoredWebhook = decode(webhook.clone())?;
            if stored.owner_id == actor.actor_id {
                changes.push(remove(webhook));
            }
        }
        self.store.apply(changes).await?;
        self.changed.notify_waiters();
        tracing::info!(
            target: "gatehouse_server::workflows",
            workflow_id = %id,
            actor_id = %actor.actor_id,
            "workflow deleted"
        );
        Ok(())
    }
}
