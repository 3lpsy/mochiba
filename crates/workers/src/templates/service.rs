use super::{
    references::is_template_referenced,
    resolve::{KIND, build},
};
use gatehouse_store::Change;
use mochiba_state::{Gatehouse, Principal, ServerError, workers::Template};
use std::future::Future;
use wire_workers::{StoredWorkerTemplate, WorkerTemplateRecord, WorkerTemplateSource};

/// Administrator management of stored templates; file templates are read-only here.
pub trait WorkerTemplates {
    /// Every template, file ones first, with the source each comes from.
    fn worker_templates(
        &self,
    ) -> impl Future<Output = Result<Vec<(Template, WorkerTemplateSource)>, ServerError>> + Send;
    /// A template by id without an access check, for display and cleanup.
    fn find_worker_template(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<Template>, ServerError>> + Send;
    fn worker_template_record(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<WorkerTemplateRecord, ServerError>> + Send;
    fn put_worker_template(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        value: StoredWorkerTemplate,
    ) -> impl Future<Output = Result<WorkerTemplateRecord, ServerError>> + Send;
    fn delete_worker_template(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkerTemplates for Gatehouse {
    async fn worker_templates(&self) -> Result<Vec<(Template, WorkerTemplateSource)>, ServerError> {
        let mut output: Vec<_> = self
            .workers
            .templates
            .values()
            .map(|template| (template.clone(), WorkerTemplateSource::Static))
            .collect();
        let mut after = None;
        loop {
            let page = self.store.list_page(KIND, after.as_deref(), 100).await?;
            for document in page.documents {
                if let Some(template) = super::resolve(self, &document.id).await?
                    && !self.workers.templates.contains_key(&document.id)
                {
                    output.push((template, WorkerTemplateSource::Stored));
                }
            }
            after = page.next;
            if after.is_none() {
                return Ok(output);
            }
        }
    }

    async fn find_worker_template(&self, id: &str) -> Result<Option<Template>, ServerError> {
        super::resolve(self, id).await
    }

    async fn worker_template_record(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<WorkerTemplateRecord, ServerError> {
        actor.ensure_admin()?;
        if let Some(template) = self.workers.templates.get(id) {
            return Ok(WorkerTemplateRecord {
                revision: None,
                value: None,
                source: WorkerTemplateSource::Static,
                read_only: true,
                is_base_available: true,
                summary: Some(template.summary.clone()),
            });
        }
        mochiba_state::service::ensure_name(id)?;
        let (document, value): (_, StoredWorkerTemplate) = self.document(KIND, id).await?;
        // A base removed from the file, or one that no longer admits the value, leaves no summary.
        let summary = build(self, value.clone())
            .ok()
            .map(|template| template.summary);
        Ok(WorkerTemplateRecord {
            revision: Some(document.revision),
            is_base_available: self.workers.templates.contains_key(&value.base_template_id),
            value: Some(value),
            source: WorkerTemplateSource::Stored,
            read_only: false,
            summary,
        })
    }

    async fn put_worker_template(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        value: StoredWorkerTemplate,
    ) -> Result<WorkerTemplateRecord, ServerError> {
        actor.ensure_admin()?;
        if self.workers.templates.contains_key(&value.id) {
            return Err(ServerError::Forbidden);
        }
        build(self, value.clone()).map_err(|error| match error {
            ServerError::NotFound => ServerError::Invalid,
            error => error,
        })?;
        let guard = self.mutation.lock().await;
        if let Some(current) = self.store.get(KIND, &value.id).await? {
            let current: StoredWorkerTemplate =
                serde_json::from_value(current.value).map_err(|_| ServerError::Unavailable)?;
            // Cleanup of a lease checks its base's fingerprint; a new backend needs a new id.
            if current.base_template_id != value.base_template_id {
                return Err(ServerError::Conflict);
            }
        }
        self.save(KIND, &value.id, expected_revision, &value)
            .await?;
        tracing::info!(target: "gatehouse_server::workers::templates",
            template = %value.id, base = %value.base_template_id, actor = %actor.actor_id,
            "worker template saved");
        drop(guard);
        self.worker_template_record(actor, &value.id).await
    }

    async fn delete_worker_template(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        if self.workers.templates.contains_key(id) {
            return Err(ServerError::Forbidden);
        }
        mochiba_state::service::ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        let document = self
            .store
            .get(KIND, id)
            .await?
            .ok_or(ServerError::NotFound)?;
        if document.revision != expected_revision || is_template_referenced(self, id).await? {
            return Err(ServerError::Conflict);
        }
        self.store
            .apply(vec![Change {
                kind: KIND.into(),
                id: id.into(),
                expected_revision: Some(expected_revision),
                value: None,
            }])
            .await?;
        self.changed.notify_waiters();
        tracing::info!(target: "gatehouse_server::workers::templates",
            template = %id, actor = %actor.actor_id, "worker template deleted");
        Ok(())
    }
}
