use super::auth::{DEDUP_KIND, DELIVERY_KIND, StoredDedup};
use crate::model::decode;
use gatehouse_store::Change;
use mochiba_state::{Gatehouse, ServerError, service::now};
use std::{collections::BTreeMap, future::Future};

const DEDUP_RETENTION_SECS: u64 = 86_400;
const MAX_DELIVERIES_PER_WORKFLOW: usize = 100;

pub trait WorkflowWebhookSweep {
    fn sweep_workflow_webhooks(&self) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkflowWebhookSweep for Gatehouse {
    async fn sweep_workflow_webhooks(&self) -> Result<(), ServerError> {
        let clock = now();
        purge_expired_dedup(self, clock).await?;
        trim_webhook_deliveries(self).await?;
        self.prune_rate_limits(clock).await;
        Ok(())
    }
}

async fn purge_expired_dedup(server: &Gatehouse, clock: u64) -> Result<(), ServerError> {
    let mut after = None;
    let mut expired = Vec::new();
    loop {
        let page = server
            .store
            .list_page(DEDUP_KIND, after.as_deref(), 200)
            .await?;
        for doc in page.documents {
            let rev = doc.revision;
            let id = doc.id.clone();
            let entry: StoredDedup = decode(doc)?;
            if clock.saturating_sub(entry.received_at) >= DEDUP_RETENTION_SECS {
                expired.push((id, rev));
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    for chunk in expired.chunks(100) {
        let changes = chunk
            .iter()
            .map(|(id, rev)| Change {
                kind: DEDUP_KIND.into(),
                id: id.clone(),
                expected_revision: Some(*rev),
                value: None,
            })
            .collect();
        let _ = server.store.apply(changes).await;
    }
    Ok(())
}

async fn trim_webhook_deliveries(server: &Gatehouse) -> Result<(), ServerError> {
    let mut after = None;
    let mut grouped: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
    loop {
        let page = server
            .store
            .list_page(DELIVERY_KIND, after.as_deref(), 200)
            .await?;
        for doc in page.documents {
            // Key format: "{owner_uuid(36)}-{workflow_uuid(36)}-{receipt_uuid(36)}"
            if doc.id.len() >= 73 {
                let prefix = doc.id[..73].to_owned();
                grouped
                    .entry(prefix)
                    .or_default()
                    .push((doc.id, doc.revision));
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    let mut to_remove = Vec::new();
    for entries in grouped.values() {
        if entries.len() > MAX_DELIVERIES_PER_WORKFLOW {
            let excess = entries.len() - MAX_DELIVERIES_PER_WORKFLOW;
            to_remove.extend(entries[..excess].iter().cloned());
        }
    }
    for chunk in to_remove.chunks(100) {
        let changes = chunk
            .iter()
            .map(|(id, rev)| Change {
                kind: DELIVERY_KIND.into(),
                id: id.clone(),
                expected_revision: Some(*rev),
                value: None,
            })
            .collect();
        let _ = server.store.apply(changes).await;
    }
    Ok(())
}
