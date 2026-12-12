use mochiba_state::{Gatehouse, ServerError, workers::Record};
use serde_json::Value;

/// A live lease or an active workflow naming the template. A profile's agent-tool
/// `allowed_worker_templates` is an allow-list and never blocks a delete.
pub(super) async fn is_template_referenced(
    server: &Gatehouse,
    id: &str,
) -> Result<bool, ServerError> {
    // Slots exist until a lease's resources are released, so they bound the live leases.
    for slot in documents(server, "worker_slots").await? {
        let lease: String = serde_json::from_value(slot).map_err(|_| ServerError::Unavailable)?;
        if let Some(document) = server.store.get("worker_leases", &lease).await? {
            let record: Record =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if record.lease.template_id == id {
                return Ok(true);
            }
        }
    }
    for workflow in documents(server, "workflows").await? {
        let is_archived = workflow.get("is_archived").and_then(Value::as_bool) == Some(true);
        if !is_archived
            && workflow
                .pointer("/definition/target/template_id")
                .and_then(Value::as_str)
                == Some(id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn documents(server: &Gatehouse, kind: &str) -> Result<Vec<Value>, ServerError> {
    let mut values = Vec::new();
    let mut after = None;
    loop {
        let page = server.store.list_page(kind, after.as_deref(), 100).await?;
        values.extend(page.documents.into_iter().map(|document| document.value));
        after = page.next;
        if after.is_none() {
            return Ok(values);
        }
    }
}
