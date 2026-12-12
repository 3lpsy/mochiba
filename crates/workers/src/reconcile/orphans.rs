use mochiba_state::{Gatehouse, ServerError, service::now, workers::Record};
use std::collections::HashSet;
use uuid::Uuid;

const ORPHAN_GRACE_SECONDS: u64 = 60;

pub(super) async fn reconcile_orphans_pass(server: &Gatehouse) -> Result<(), ServerError> {
    // Key deduplication by (backend fingerprint, compute_id) so distinct pools clean up their own state.
    let mut reaped: HashSet<(String, Uuid)> = HashSet::new();
    for (template_id, template) in &server.workers.templates {
        // Capture snapshot time before reading active IDs so slow backends cannot age fresh leases.
        let snapshot_secs = now();
        let active_ids = active_compute_ids(server).await?;
        let managed = match gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::DeployerList,
            template.driver.list_managed(),
        )
        .await
        {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(target: "gatehouse_server::workers::reconcile", template=%template_id, %error, "failed to list managed worker resources");
                continue;
            }
        };
        for compute_id in managed {
            let dedup_key = (template.fingerprint.clone(), compute_id);
            if active_ids.contains(&compute_id) || reaped.contains(&dedup_key) {
                continue;
            }
            if !is_reclaimable_orphan(template_id, compute_id, snapshot_secs) {
                continue;
            }
            // Re-verify immediately before destroy in case a lease was reserved after the snapshot.
            if is_compute_id_active(server, compute_id).await? {
                continue;
            }
            match gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::DeployerDestroy,
                template.driver.destroy(compute_id),
            )
            .await
            {
                Ok(()) => {
                    reaped.insert(dedup_key);
                    tracing::info!(target: "gatehouse_server::workers::reconcile", template=%template_id, compute_id=%compute_id, "destroyed orphaned worker resource");
                }
                Err(error) => {
                    tracing::warn!(target: "gatehouse_server::workers::reconcile", template=%template_id, compute_id=%compute_id, %error, "failed to destroy orphaned worker resource");
                }
            }
        }
    }
    Ok(())
}

async fn is_compute_id_active(server: &Gatehouse, compute_id: Uuid) -> Result<bool, ServerError> {
    Ok(active_compute_ids(server).await?.contains(&compute_id))
}

async fn active_compute_ids(server: &Gatehouse) -> Result<HashSet<Uuid>, ServerError> {
    let mut ids = HashSet::new();
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("worker_slots", after.as_deref(), 100)
            .await?;
        for doc in page.documents {
            let Ok(lease_id): Result<Uuid, _> = serde_json::from_value(doc.value) else {
                tracing::warn!(target: "gatehouse_server::workers::reconcile", slot=%doc.id, "skipping unreadable worker slot record");
                continue;
            };
            let Some(lease_doc) = server
                .store
                .get("worker_leases", &lease_id.to_string())
                .await?
            else {
                tracing::warn!(target: "gatehouse_server::workers::reconcile", slot=%doc.id, lease=%lease_id, "skipping dangling worker slot with missing lease");
                continue;
            };
            let Ok(row): Result<Record, _> = serde_json::from_value(lease_doc.value) else {
                tracing::warn!(target: "gatehouse_server::workers::reconcile", slot=%doc.id, lease=%lease_id, "skipping unreadable worker lease record");
                continue;
            };
            ids.insert(row.compute_id);
        }
        after = page.next;
        if after.is_none() {
            return Ok(ids);
        }
    }
}

fn is_reclaimable_orphan(template_id: &str, compute_id: Uuid, snapshot_secs: u64) -> bool {
    if compute_id.get_version_num() != 7 {
        tracing::warn!(target: "gatehouse_server::workers::reconcile", template=%template_id, compute_id=%compute_id, "skipping non-v7 managed worker resource");
        return false;
    }
    let Some(timestamp) = compute_id.get_timestamp() else {
        tracing::warn!(target: "gatehouse_server::workers::reconcile", template=%template_id, compute_id=%compute_id, "skipping managed worker resource without timestamp");
        return false;
    };
    let (created_secs, _) = timestamp.to_unix();
    // Leave recently created compute IDs alone to avoid racing in-flight worker reservations.
    snapshot_secs >= created_secs.saturating_add(ORPHAN_GRACE_SECONDS)
}
