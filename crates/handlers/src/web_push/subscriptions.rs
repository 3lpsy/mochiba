use crate::notifications::account_owner;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, CreateWebPushSubscriptionRequest, MAX_PUSH_SUBSCRIPTIONS_PER_USER, RequestId,
    WebPushConfigResponse, WebPushSubscriptionListResponse,
};
use mochiba_extractors::BrowserActor;
use mochiba_state::{Gatehouse, ServerError, service::now};
use notifications::{WebPushSubscriptionRecord, endpoint_hash_hex, sanitize_label, validate_keys};
use serde_json::{Value, json};

const MAX_SUBSCRIBE_PER_MINUTE: usize = 20;
const SUBSCRIBE_RATE_LIMIT_WINDOW_SECS: u64 = 60;
const MAX_RATE_LIMIT_USERS: usize = 4096;

pub async fn config(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
) -> Result<Json<WebPushConfigResponse>, ServerError> {
    let _owner = account_owner(&server, &actor).await?;
    Ok(Json(WebPushConfigResponse {
        enabled: server.web_push.is_some(),
        vapid_public_key: server
            .web_push
            .as_ref()
            .map(|service| service.vapid_public_key().to_owned()),
    }))
}

pub async fn list_subscriptions(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
) -> Result<Json<WebPushSubscriptionListResponse>, ServerError> {
    let owner = account_owner(&server, &actor).await?;
    let page = server
        .store
        .list_prefix("web_push_subscriptions", &format!("{owner}:"), None, 32)
        .await?;
    let mut subscriptions = Vec::with_capacity(page.documents.len());
    for doc in page.documents {
        let record: WebPushSubscriptionRecord =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        subscriptions.push(record.summary());
    }
    subscriptions.sort_by_key(|sub| sub.created_at);
    Ok(Json(WebPushSubscriptionListResponse { subscriptions }))
}

pub async fn create_subscription(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
    Json(request): Json<CreateWebPushSubscriptionRequest>,
) -> Result<Response, ServerError> {
    let owner = account_owner(&server, &actor).await?;
    let service = server.web_push.clone().ok_or(ServerError::Unavailable)?;
    enforce_subscribe_rate_limit(&server, owner).await?;

    // Run key validation and concurrency-bounded DNS SSRF resolution before acquiring server.mutation.
    let keys = validate_keys(&request.keys.p256dh, &request.keys.auth)
        .map_err(|_| ServerError::Invalid)?;
    let permit = server
        .web_push_slots
        .acquire()
        .await
        .map_err(|_| ServerError::Unavailable)?;
    let url = service
        .validate_and_resolve_endpoint(&request.endpoint)
        .await
        .map_err(|_| ServerError::Invalid)?;
    drop(permit);
    let endpoint_host = url.host_str().ok_or(ServerError::Invalid)?.to_owned();
    let label = sanitize_label(request.label.as_deref(), &endpoint_host);
    let endpoint_hash = endpoint_hash_hex(&request.endpoint);

    let _guard = server.mutation.lock().await;
    let prefix = format!("{owner}:");
    let page = server
        .store
        .list_prefix("web_push_subscriptions", &prefix, None, 32)
        .await?;

    for doc in &page.documents {
        let mut existing: WebPushSubscriptionRecord =
            serde_json::from_value(doc.value.clone()).map_err(|_| ServerError::Unavailable)?;
        if existing.endpoint_hash == endpoint_hash {
            existing.endpoint = request.endpoint;
            existing.endpoint_host = endpoint_host;
            existing.p256dh = keys.p256dh_b64;
            existing.auth = (*keys.auth_b64).clone();
            existing.label = label;
            server
                .save(
                    "web_push_subscriptions",
                    &doc.id,
                    Some(doc.revision),
                    &existing,
                )
                .await?;
            return Ok((StatusCode::OK, Json(existing.summary())).into_response());
        }
    }

    if page.documents.len() >= MAX_PUSH_SUBSCRIPTIONS_PER_USER {
        return Err(ServerError::Invalid);
    }

    let id = RequestId::new();
    let record = WebPushSubscriptionRecord {
        id,
        owner,
        endpoint: request.endpoint,
        endpoint_hash,
        endpoint_host,
        p256dh: keys.p256dh_b64,
        auth: (*keys.auth_b64).clone(),
        label,
        created_at: now(),
        last_used_at: None,
    };
    server
        .save(
            "web_push_subscriptions",
            &format!("{owner}:{id}"),
            None,
            &record,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(record.summary())).into_response())
}

pub async fn delete_subscription(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    let owner = account_owner(&server, &actor).await?;
    let parsed: RequestId = id.parse().map_err(|_| ServerError::Invalid)?;
    let _guard = server.mutation.lock().await;
    let key = format!("{owner}:{parsed}");
    let doc = server
        .store
        .get("web_push_subscriptions", &key)
        .await?
        .ok_or(ServerError::NotFound)?;
    server
        .store
        .apply(vec![Change {
            kind: "web_push_subscriptions".into(),
            id: key,
            expected_revision: Some(doc.revision),
            value: None,
        }])
        .await?;
    Ok(Json(json!({ "deleted": true })))
}

async fn enforce_subscribe_rate_limit(
    server: &Gatehouse,
    owner: ActorId,
) -> Result<(), ServerError> {
    let current = now();
    let cutoff = current.saturating_sub(SUBSCRIBE_RATE_LIMIT_WINDOW_SECS);
    let mut map = server.web_push_subscribe_rate_limits.lock().await;
    if map.len() > MAX_RATE_LIMIT_USERS {
        map.retain(|_, window| window.back().is_some_and(|&ts| ts > cutoff));
    }
    let window = map.entry(owner).or_default();
    while window.front().is_some_and(|&ts| ts <= cutoff) {
        window.pop_front();
    }
    if window.len() >= MAX_SUBSCRIBE_PER_MINUTE {
        return Err(ServerError::TooManyRequests);
    }
    window.push_back(current);
    Ok(())
}
