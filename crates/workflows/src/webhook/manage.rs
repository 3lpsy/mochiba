use super::auth::{
    DELIVERY_KIND, StoredWebhook, WEBHOOK_KIND, delivery_key, delivery_prefix, generate_secret,
};
use crate::{
    access::{workflow_access, workflow_launch_access},
    definitions::{remove, workflow_record, write_workflow},
    model::decode,
};
use gatehouse_wire::{EnsureValid, RequestId};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{change, now},
};
use std::future::Future;
use wire_workflows::{
    WorkflowPage, WorkflowWebhookConfig, WorkflowWebhookDelivery, WorkflowWebhookSecretResponse,
};

pub trait WorkflowWebhookManagement {
    fn get_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> impl Future<Output = Result<WorkflowWebhookConfig, ServerError>> + Send;
    fn enable_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> impl Future<Output = Result<WorkflowWebhookSecretResponse, ServerError>> + Send;
    fn rotate_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> impl Future<Output = Result<WorkflowWebhookSecretResponse, ServerError>> + Send;
    fn disable_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn list_workflow_webhook_deliveries(
        &self,
        actor: &Principal,
        id: RequestId,
        after: Option<RequestId>,
    ) -> impl Future<Output = Result<WorkflowPage<WorkflowWebhookDelivery>, ServerError>> + Send;
}

impl WorkflowWebhookManagement for Gatehouse {
    async fn get_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> Result<WorkflowWebhookConfig, ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let (_, record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        let Some(doc) = self.store.get(WEBHOOK_KIND, &id.to_string()).await? else {
            return Ok(disabled_config());
        };
        let stored: StoredWebhook = decode(doc)?;
        if stored.owner_id != actor.actor_id || !stored.enabled {
            return Ok(disabled_config());
        }
        Ok(WorkflowWebhookConfig {
            enabled: true,
            secret_prefix: Some(stored.secret_prefix),
            created_at: Some(stored.created_at),
            rotated_at: Some(stored.rotated_at),
        })
    }

    async fn enable_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> Result<WorkflowWebhookSecretResponse, ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (wf_doc, mut record) = workflow_record(self, actor, id).await?;
        if record.is_archived {
            return Err(ServerError::Conflict);
        }
        workflow_launch_access(self, actor, &record).await?;
        let wh_key = id.to_string();
        let existing = self.store.get(WEBHOOK_KIND, &wh_key).await?;
        let (expected_rev, version, created_at) = if let Some(doc) = existing {
            let stored: StoredWebhook = decode(doc.clone())?;
            if stored.owner_id != actor.actor_id {
                return Err(ServerError::Conflict);
            }
            (Some(doc.revision), stored.version + 1, stored.created_at)
        } else {
            (None, 1, now())
        };
        let ts = now();
        let (secret, prefix, hash, sealed) =
            generate_secret(self.vault()?, actor.actor_id, id, version)?;
        let stored = StoredWebhook {
            owner_id: actor.actor_id,
            enabled: true,
            secret_hash: hash,
            secret_prefix: prefix.clone(),
            secret_sealed: Some(sealed),
            version,
            created_at,
            rotated_at: ts,
        };
        record.has_webhook = true;
        let wh_change = change(WEBHOOK_KIND, &wh_key, expected_rev, &stored)?;
        write_workflow(self, &record, Some(wf_doc.revision), vec![wh_change]).await?;
        Ok(WorkflowWebhookSecretResponse {
            secret: secret.as_str().to_owned(),
            secret_prefix: prefix,
            rotated_at: ts,
        })
    }

    async fn rotate_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> Result<WorkflowWebhookSecretResponse, ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (_, record) = workflow_record(self, actor, id).await?;
        if record.is_archived {
            return Err(ServerError::Conflict);
        }
        workflow_launch_access(self, actor, &record).await?;
        let wh_key = id.to_string();
        let doc = self
            .store
            .get(WEBHOOK_KIND, &wh_key)
            .await?
            .ok_or(ServerError::NotFound)?;
        let mut stored: StoredWebhook = decode(doc.clone())?;
        if stored.owner_id != actor.actor_id || !stored.enabled {
            return Err(ServerError::NotFound);
        }
        let version = stored.version + 1;
        let ts = now();
        let (secret, prefix, hash, sealed) =
            generate_secret(self.vault()?, actor.actor_id, id, version)?;
        stored.version = version;
        stored.secret_hash = hash;
        stored.secret_prefix = prefix.clone();
        stored.secret_sealed = Some(sealed);
        stored.rotated_at = ts;
        self.save(WEBHOOK_KIND, &wh_key, Some(doc.revision), &stored)
            .await?;
        Ok(WorkflowWebhookSecretResponse {
            secret: secret.as_str().to_owned(),
            secret_prefix: prefix,
            rotated_at: ts,
        })
    }

    async fn disable_workflow_webhook(
        &self,
        actor: &Principal,
        id: RequestId,
    ) -> Result<(), ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (wf_doc, mut record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        let wh_key = id.to_string();
        let doc = self
            .store
            .get(WEBHOOK_KIND, &wh_key)
            .await?
            .ok_or(ServerError::NotFound)?;
        let stored: StoredWebhook = decode(doc.clone())?;
        if stored.owner_id != actor.actor_id {
            return Err(ServerError::NotFound);
        }
        record.has_webhook = false;
        write_workflow(self, &record, Some(wf_doc.revision), vec![remove(doc)]).await
    }

    async fn list_workflow_webhook_deliveries(
        &self,
        actor: &Principal,
        id: RequestId,
        after: Option<RequestId>,
    ) -> Result<WorkflowPage<WorkflowWebhookDelivery>, ServerError> {
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let (_, record) = workflow_record(self, actor, id).await?;
        workflow_access(self, actor, &record).await?;
        let prefix = delivery_prefix(actor.actor_id, id);
        let cursor = after.map(|rid| delivery_key(actor.actor_id, id, rid));
        let page = self
            .store
            .list_prefix_before(DELIVERY_KIND, &prefix, cursor.as_deref(), 25)
            .await?;
        let items: Vec<WorkflowWebhookDelivery> = page
            .documents
            .into_iter()
            .map(decode)
            .collect::<Result<_, _>>()?;
        Ok(WorkflowPage {
            next: page.next.and_then(|_| items.last().map(|d| d.id)),
            items,
        })
    }
}

fn disabled_config() -> WorkflowWebhookConfig {
    WorkflowWebhookConfig {
        enabled: false,
        secret_prefix: None,
        created_at: None,
        rotated_at: None,
    }
}
