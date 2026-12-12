use super::{
    auth::{
        DEDUP_KIND, StoredDedup, StoredWebhook, WEBHOOK_KIND, WebhookAuthHeaders, dedup_key,
        verify_webhook_auth,
    },
    commit::commit_webhook_run,
    limits::{
        consume_post_auth_quota, is_pre_auth_throttled, record_delivery, record_pre_auth_failure,
        sanitize_header_opt,
    },
};
use crate::{
    access::workflow_principal,
    model::{Record, decode},
    webhook_template::{WebhookTemplateContext, render_webhook_steps},
};
use gatehouse_wire::{EnsureValid, RequestId};
use mochiba_state::{Gatehouse, ServerError, service::now};
use std::future::Future;
use wire_workflows::WorkflowWebhookTriggerResponse;

const DEDUP_TTL_SECS: u64 = 86_400;

pub struct WebhookTriggerRequest<'a> {
    pub workflow_id: RequestId,
    pub source_bucket: String,
    pub auth: WebhookAuthHeaders,
    pub event: Option<String>,
    pub delivery_id: Option<String>,
    pub body: &'a [u8],
}

pub trait WorkflowWebhookTrigger {
    fn trigger_workflow_webhook(
        &self,
        request: WebhookTriggerRequest<'_>,
    ) -> impl Future<Output = Result<WorkflowWebhookTriggerResponse, ServerError>> + Send;
}

impl WorkflowWebhookTrigger for Gatehouse {
    async fn trigger_workflow_webhook(
        &self,
        request: WebhookTriggerRequest<'_>,
    ) -> Result<WorkflowWebhookTriggerResponse, ServerError> {
        if !self.is_workflow_enabled {
            return Err(ServerError::Unavailable);
        }
        if request.workflow_id.ensure_valid().is_err() {
            return Err(ServerError::Unauthenticated);
        }
        let clock = now();
        let stored = authenticate_webhook(self, &request, clock).await?;
        // Post-auth per-workflow quota is evaluated ONLY AFTER constant-time auth succeeds.
        if !consume_post_auth_quota(self, request.workflow_id, clock).await {
            return Err(ServerError::RateLimited);
        }
        dispatch_authenticated_webhook(self, &stored, &request, clock).await
    }
}

async fn authenticate_webhook(
    server: &Gatehouse,
    request: &WebhookTriggerRequest<'_>,
    clock: u64,
) -> Result<StoredWebhook, ServerError> {
    if is_pre_auth_throttled(server, &request.source_bucket, clock).await {
        return Err(ServerError::RateLimited);
    }
    let Some(hook_doc) = server
        .store
        .get(WEBHOOK_KIND, &request.workflow_id.to_string())
        .await?
    else {
        return Err(fail_pre_auth(server, request, clock).await);
    };
    let stored: StoredWebhook = decode(hook_doc)?;
    let wf_key = format!("{}-{}", stored.owner_id, request.workflow_id);
    let Some(wf_doc) = server.store.get("workflows", &wf_key).await? else {
        return Err(fail_pre_auth(server, request, clock).await);
    };
    let record: Record = decode(wf_doc)?;
    if record.is_archived
        || !record.has_webhook
        || !verify_webhook_auth(
            server,
            request.workflow_id,
            &stored,
            &request.auth,
            request.body,
        )
    {
        return Err(fail_pre_auth(server, request, clock).await);
    }
    Ok(stored)
}

async fn fail_pre_auth(
    server: &Gatehouse,
    request: &WebhookTriggerRequest<'_>,
    clock: u64,
) -> ServerError {
    if record_pre_auth_failure(server, &request.source_bucket, request.workflow_id, clock).await {
        ServerError::RateLimited
    } else {
        ServerError::Unauthenticated
    }
}

async fn dispatch_authenticated_webhook(
    server: &Gatehouse,
    stored: &StoredWebhook,
    request: &WebhookTriggerRequest<'_>,
    clock: u64,
) -> Result<WorkflowWebhookTriggerResponse, ServerError> {
    let event_clean = sanitize_header_opt(request.event.as_deref());
    let delivery_clean = sanitize_header_opt(request.delivery_id.as_deref());
    let _guard = server.mutation.lock().await;
    let (wf_doc, record) = reverify_webhook_locked(server, stored, request.workflow_id).await?;
    if let Some(did) = delivery_clean.as_deref() {
        let dkey = dedup_key(stored.owner_id, request.workflow_id, did);
        if let Some(doc) = server.store.get(DEDUP_KIND, &dkey).await? {
            let old: StoredDedup = decode(doc)?;
            if clock.saturating_sub(old.received_at) < DEDUP_TTL_SECS {
                return Ok(WorkflowWebhookTriggerResponse {
                    accepted: true,
                    deduplicated: true,
                    run_id: Some(old.run_id),
                    delivery_id: delivery_clean,
                });
            }
        }
    }
    let grant = match workflow_principal(server, &record, None).await {
        Ok(g) => g,
        Err(ServerError::Forbidden | ServerError::NotFound) => {
            record_delivery(
                server,
                stored.owner_id,
                request.workflow_id,
                event_clean,
                delivery_clean,
                "rejected",
                None,
                Some("Owner permissions no longer allow this workflow."),
            )
            .await;
            return Err(ServerError::Forbidden);
        }
        Err(e) => return Err(e),
    };
    if record.is_paused || record.active.is_some() {
        record_delivery(
            server,
            stored.owner_id,
            request.workflow_id,
            event_clean,
            delivery_clean,
            "conflict",
            None,
            Some("Workflow is paused or already running."),
        )
        .await;
        return Err(ServerError::Conflict);
    }
    let Ok(rendered_steps) = render_webhook_steps(
        &record.definition.steps,
        &WebhookTemplateContext {
            event: event_clean.as_deref(),
            delivery_id: delivery_clean.as_deref(),
            raw_body: request.body,
        },
    ) else {
        record_delivery(
            server,
            stored.owner_id,
            request.workflow_id,
            event_clean,
            delivery_clean,
            "rejected",
            None,
            Some("Rendered workflow step was empty."),
        )
        .await;
        return Err(ServerError::Invalid);
    };
    commit_webhook_run(
        server,
        stored,
        wf_doc,
        record,
        request.workflow_id,
        grant,
        rendered_steps,
        event_clean,
        delivery_clean,
        clock,
    )
    .await
}

async fn reverify_webhook_locked(
    server: &Gatehouse,
    stored: &StoredWebhook,
    workflow_id: RequestId,
) -> Result<(gatehouse_store::Document, Record), ServerError> {
    let wf_key = format!("{}-{workflow_id}", stored.owner_id);
    let (wf_doc, record): (_, Record) = server.document("workflows", &wf_key).await?;
    // Re-verify webhook state and secret version under mutation lock to prevent disable/rotate TOCTOU.
    if record.is_archived || !record.has_webhook {
        return Err(ServerError::Unauthenticated);
    }
    let Some(current_hook_doc) = server
        .store
        .get(WEBHOOK_KIND, &workflow_id.to_string())
        .await?
    else {
        return Err(ServerError::Unauthenticated);
    };
    let current_hook: StoredWebhook = decode(current_hook_doc)?;
    if !current_hook.enabled
        || current_hook.version != stored.version
        || current_hook.owner_id != stored.owner_id
    {
        return Err(ServerError::Unauthenticated);
    }
    Ok((wf_doc, record))
}
