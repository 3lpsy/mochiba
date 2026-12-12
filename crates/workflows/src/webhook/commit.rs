use super::auth::{DEDUP_KIND, DELIVERY_KIND, StoredDedup, StoredWebhook, dedup_key, delivery_key};
use crate::{
    model::Record,
    runs::{WebhookRunLaunch, begin_webhook_workflow_run},
};
use gatehouse_wire::RequestId;
use mochiba_state::{Gatehouse, ServerError, service::change};
use wire_workflows::{WorkflowTrigger, WorkflowWebhookDelivery, WorkflowWebhookTriggerResponse};

#[allow(clippy::too_many_arguments)]
pub(super) async fn commit_webhook_run(
    server: &Gatehouse,
    stored: &StoredWebhook,
    wf_doc: gatehouse_store::Document,
    record: Record,
    workflow_id: RequestId,
    grant: mochiba_state::Principal,
    rendered_steps: Vec<String>,
    event_clean: Option<String>,
    delivery_clean: Option<String>,
    clock: u64,
) -> Result<WorkflowWebhookTriggerResponse, ServerError> {
    let run_id = RequestId::new();
    let receipt_id = RequestId::new();
    let receipt = WorkflowWebhookDelivery {
        id: receipt_id,
        received_at: clock,
        event: event_clean.clone(),
        delivery_id: delivery_clean.clone(),
        status: "accepted".into(),
        run_id: Some(run_id),
        detail: None,
    };
    let mut extra = vec![change(
        DELIVERY_KIND,
        &delivery_key(stored.owner_id, workflow_id, receipt_id),
        None,
        &receipt,
    )?];
    if let Some(did) = delivery_clean.as_deref() {
        let dkey = dedup_key(stored.owner_id, workflow_id, did);
        let existing_rev = server
            .store
            .get(DEDUP_KIND, &dkey)
            .await?
            .map(|d| d.revision);
        extra.push(change(
            DEDUP_KIND,
            &dkey,
            existing_rev,
            &StoredDedup {
                received_at: clock,
                run_id,
            },
        )?);
    }
    let trigger = WorkflowTrigger::Webhook {
        delivery_id: delivery_clean.clone(),
        event: event_clean,
    };
    begin_webhook_workflow_run(
        server,
        wf_doc,
        record,
        WebhookRunLaunch {
            id: run_id,
            grant,
            steps: rendered_steps,
            trigger,
            extra_changes: extra,
        },
    )
    .await?;
    Ok(WorkflowWebhookTriggerResponse {
        accepted: true,
        deduplicated: false,
        run_id: Some(run_id),
        delivery_id: delivery_clean,
    })
}
