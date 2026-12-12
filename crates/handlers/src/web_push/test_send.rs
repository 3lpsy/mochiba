use crate::notifications::account_owner;
use axum::{Json, extract::State};
use gatehouse_store::{Change, Document, StoreError};
use gatehouse_wire::{ActorId, WebPushEventKind, WebPushPayload, WebPushTestResponse};
use mochiba_extractors::BrowserActor;
use mochiba_state::{Gatehouse, ServerError, service::now};
use notifications::{DeliveryOutcome, WebPushService, WebPushSubscriptionRecord};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Semaphore, task::JoinSet};

const MAX_TEST_PUSHES_PER_MINUTE: usize = 5;
const TEST_RATE_LIMIT_WINDOW_SECS: u64 = 60;
const MAX_RATE_LIMIT_USERS: usize = 4096;
const MAX_CONCURRENT_TEST_SENDS: usize = 4;
const TEST_PUSH_OVERALL_TIMEOUT: Duration = Duration::from_secs(15);
const TEST_PUSH_TTL_SECS: u32 = 300;

pub async fn send_test(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
) -> Result<Json<WebPushTestResponse>, ServerError> {
    let owner = account_owner(&server, &actor).await?;
    let service = server.web_push.clone().ok_or(ServerError::Unavailable)?;
    enforce_test_rate_limit(&server, owner).await?;

    let page = server
        .store
        .list_prefix("web_push_subscriptions", &format!("{owner}:"), None, 32)
        .await?;
    let total = page.documents.len();
    if total == 0 {
        return Ok(Json(WebPushTestResponse {
            sent: 0,
            failed: 0,
            pruned: 0,
        }));
    }

    let payload = Arc::new(WebPushPayload {
        title: WebPushEventKind::Test.label().to_owned(),
        body: "Browser push notifications are connected.".to_owned(),
        event_type: WebPushEventKind::Test,
        session_id: None,
        url: "/settings/me".to_owned(),
    });
    let call_slots = Arc::new(Semaphore::new(MAX_CONCURRENT_TEST_SENDS));
    let mut tasks = JoinSet::new();

    for doc in page.documents {
        let server_task = server.clone();
        let service_task = service.clone();
        let payload_task = payload.clone();
        let call_slots_task = call_slots.clone();
        tasks.spawn(async move {
            deliver_single_test(
                server_task,
                service_task,
                payload_task,
                call_slots_task,
                doc,
            )
            .await
        });
    }

    let mut sent = 0usize;
    let mut failed = 0usize;
    let mut pruned = 0usize;
    let collect = async {
        while let Some(result) = tasks.join_next().await {
            match result {
                Ok(DeliveryOutcome::Delivered) => sent += 1,
                Ok(DeliveryOutcome::Expired) => pruned += 1,
                Ok(DeliveryOutcome::PermanentFailure | DeliveryOutcome::TransientFailure)
                | Err(_) => failed += 1,
            }
        }
    };
    if tokio::time::timeout(TEST_PUSH_OVERALL_TIMEOUT, collect)
        .await
        .is_err()
    {
        tasks.abort_all();
        let completed = sent + failed + pruned;
        failed += total.saturating_sub(completed);
    }

    Ok(Json(WebPushTestResponse {
        sent,
        failed,
        pruned,
    }))
}

async fn deliver_single_test(
    server: Gatehouse,
    service: Arc<WebPushService>,
    payload: Arc<WebPushPayload>,
    call_slots: Arc<Semaphore>,
    doc: Document,
) -> DeliveryOutcome {
    let Ok(mut record) = serde_json::from_value::<WebPushSubscriptionRecord>(doc.value.clone())
    else {
        return DeliveryOutcome::PermanentFailure;
    };
    let Ok(local_permit) = call_slots.acquire().await else {
        return DeliveryOutcome::TransientFailure;
    };
    let Ok(global_permit) = server.web_push_slots.acquire().await else {
        return DeliveryOutcome::TransientFailure;
    };
    let outcome = service
        .send(&record, &payload, TEST_PUSH_TTL_SECS, "normal")
        .await;
    drop(global_permit);
    drop(local_permit);

    match outcome {
        DeliveryOutcome::Delivered => {
            record.last_used_at = Some(now());
            let _ = server
                .save(
                    "web_push_subscriptions",
                    &doc.id,
                    Some(doc.revision),
                    &record,
                )
                .await;
        }
        DeliveryOutcome::Expired => {
            match server
                .store
                .apply(vec![Change {
                    kind: "web_push_subscriptions".into(),
                    id: doc.id,
                    expected_revision: Some(doc.revision),
                    value: None,
                }])
                .await
            {
                Ok(_) | Err(StoreError::Conflict) => {}
                Err(error) => {
                    tracing::debug!(
                        target: "gatehouse_handlers::web_push",
                        %error,
                        "test push prune failed"
                    );
                }
            }
        }
        DeliveryOutcome::PermanentFailure | DeliveryOutcome::TransientFailure => {}
    }
    outcome
}

async fn enforce_test_rate_limit(server: &Gatehouse, owner: ActorId) -> Result<(), ServerError> {
    let current = now();
    let cutoff = current.saturating_sub(TEST_RATE_LIMIT_WINDOW_SECS);
    let mut map = server.web_push_test_rate_limits.lock().await;
    if map.len() > MAX_RATE_LIMIT_USERS {
        map.retain(|_, window| window.back().is_some_and(|&ts| ts > cutoff));
    }
    let window = map.entry(owner).or_default();
    while window.front().is_some_and(|&ts| ts <= cutoff) {
        window.pop_front();
    }
    if window.len() >= MAX_TEST_PUSHES_PER_MINUTE {
        return Err(ServerError::TooManyRequests);
    }
    window.push_back(current);
    Ok(())
}
