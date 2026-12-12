use super::auth::{DELIVERY_KIND, delivery_key};
use gatehouse_wire::{ActorId, RequestId};
use mochiba_state::{Gatehouse, service::now};
use std::collections::VecDeque;
use wire_workflows::WorkflowWebhookDelivery;

const PRE_AUTH_FAIL_LIMIT: usize = 60;
const PRE_AUTH_WORKFLOW_FAIL_LIMIT: usize = 60;
const PRE_AUTH_MAX_BUCKETS: usize = 4096;
const MAX_BUCKET_KEY_BYTES: usize = 64;
const POST_AUTH_TRIGGER_LIMIT: usize = 10;

fn normalize_bucket(bucket: &str) -> &str {
    let trimmed = bucket.trim();
    if trimmed.is_empty() {
        "direct"
    } else if trimmed.len() <= MAX_BUCKET_KEY_BYTES {
        trimmed
    } else {
        &trimmed[..trimmed.floor_char_boundary(MAX_BUCKET_KEY_BYTES)]
    }
}

pub(super) async fn is_pre_auth_throttled(server: &Gatehouse, bucket: &str, clock: u64) -> bool {
    let key = normalize_bucket(bucket);
    let mut map = server.webhook_auth_fail_limits.lock().await;
    let cutoff = clock.saturating_sub(60);
    if let Some(entries) = map.get_mut(key) {
        prune_window(entries, cutoff);
        entries.len() >= PRE_AUTH_FAIL_LIMIT
    } else {
        false
    }
}

/// Records an invalid webhook attempt per source and per workflow, returning whether the workflow fail cap tripped.
pub(super) async fn record_pre_auth_failure(
    server: &Gatehouse,
    bucket: &str,
    workflow_id: RequestId,
    clock: u64,
) -> bool {
    let key = normalize_bucket(bucket);
    let cutoff = clock.saturating_sub(60);
    {
        let mut map = server.webhook_auth_fail_limits.lock().await;
        if !map.contains_key(key) && map.len() >= PRE_AUTH_MAX_BUCKETS {
            map.retain(|_, entries| {
                prune_window(entries, cutoff);
                !entries.is_empty()
            });
            // Evict the stalest bucket if still full so callers cannot disable throttling.
            if map.len() >= PRE_AUTH_MAX_BUCKETS
                && let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, entries)| entries.back().copied().unwrap_or(0))
                    .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            }
        }
        let entries = map.entry(key.to_owned()).or_default();
        prune_window(entries, cutoff);
        entries.push_back(clock);
    }
    let mut wf_map = server.webhook_workflow_auth_fail_limits.lock().await;
    if !wf_map.contains_key(&workflow_id) && wf_map.len() >= PRE_AUTH_MAX_BUCKETS {
        wf_map.retain(|_, entries| {
            prune_window(entries, cutoff);
            !entries.is_empty()
        });
    }
    let wf_entries = wf_map.entry(workflow_id).or_default();
    prune_window(wf_entries, cutoff);
    let exceeded = wf_entries.len() >= PRE_AUTH_WORKFLOW_FAIL_LIMIT;
    wf_entries.push_back(clock);
    exceeded
}

pub(super) async fn consume_post_auth_quota(
    server: &Gatehouse,
    workflow_id: RequestId,
    clock: u64,
) -> bool {
    let mut map = server.webhook_trigger_limits.lock().await;
    let cutoff = clock.saturating_sub(60);
    let entries = map.entry(workflow_id).or_default();
    prune_window(entries, cutoff);
    if entries.len() >= POST_AUTH_TRIGGER_LIMIT {
        return false;
    }
    entries.push_back(clock);
    true
}

fn prune_window(entries: &mut VecDeque<u64>, cutoff: u64) {
    while entries.front().is_some_and(|&ts| ts <= cutoff) {
        entries.pop_front();
    }
}

pub(super) fn sanitize_header_opt(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn record_delivery(
    server: &Gatehouse,
    owner: ActorId,
    workflow: RequestId,
    event: Option<String>,
    delivery_id: Option<String>,
    status: &str,
    run_id: Option<RequestId>,
    detail: Option<&str>,
) {
    let id = RequestId::new();
    let entry = WorkflowWebhookDelivery {
        id,
        received_at: now(),
        event,
        delivery_id,
        status: status.into(),
        run_id,
        detail: detail.map(str::to_owned),
    };
    let _ = server
        .save(
            DELIVERY_KIND,
            &delivery_key(owner, workflow, id),
            None,
            &entry,
        )
        .await;
}
