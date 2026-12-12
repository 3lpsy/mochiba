use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
};
use gatehouse_wire::RequestId;
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use mochiba_workflows::{
    WebhookAuthHeaders, WebhookTriggerRequest, WorkflowDefinitions, WorkflowRecords, WorkflowRuns,
    WorkflowWebhookManagement, WorkflowWebhookTrigger,
};
use serde::Deserialize;
use serde_json::{Value, json};
use wire_workflows::{
    SaveWorkflow, Workflow, WorkflowPage, WorkflowPause, WorkflowRun, WorkflowWebhookConfig,
    WorkflowWebhookDelivery, WorkflowWebhookSecretResponse, WorkflowWebhookTriggerResponse,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    after: Option<RequestId>,
    #[serde(default)]
    archived: bool,
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn enabled(State(s): State<Gatehouse>, _: Actor) -> Result<Json<bool>, ServerError> {
    Ok(Json(s.is_workflow_enabled))
}

fn ensure_enabled(s: &Gatehouse) -> Result<(), ServerError> {
    if !s.is_workflow_enabled {
        return Err(ServerError::Unavailable);
    }
    Ok(())
}

pub async fn list(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Query(q): Query<Page>,
) -> Result<Json<WorkflowPage<Workflow>>, ServerError> {
    Ok(Json(s.list_workflows(&actor, q.after, q.archived).await?))
}

pub async fn save(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
    Json(input): Json<SaveWorkflow>,
) -> Result<Json<Workflow>, ServerError> {
    ensure_enabled(&s)?;
    Ok(Json(s.save_workflow(&actor, id, input).await?))
}

pub async fn get(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
) -> Result<Json<Workflow>, ServerError> {
    Ok(Json(s.workflow(&actor, id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteQuery {
    expected_revision: u64,
}

pub async fn delete(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
    Query(q): Query<DeleteQuery>,
) -> Result<StatusCode, ServerError> {
    s.delete_workflow(&actor, id, q.expected_revision).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn runs(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
    Query(q): Query<Page>,
) -> Result<Json<WorkflowPage<WorkflowRun>>, ServerError> {
    Ok(Json(s.workflow_runs(&actor, id, q.after).await?))
}

pub async fn start(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, run)): Path<(RequestId, RequestId)>,
) -> Result<Json<WorkflowRun>, ServerError> {
    ensure_enabled(&s)?;
    Ok(Json(s.manual_workflow_run(&actor, id, run).await?))
}

pub async fn cancel(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, run)): Path<(RequestId, RequestId)>,
) -> Result<Json<WorkflowRun>, ServerError> {
    Ok(Json(s.cancel_workflow_run(&actor, id, run).await?))
}

pub async fn pause(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
    Json(input): Json<WorkflowPause>,
) -> Result<Json<Workflow>, ServerError> {
    if !input.is_paused {
        ensure_enabled(&s)?;
    }
    Ok(Json(s.pause_workflow(&actor, id, input.is_paused).await?))
}

pub async fn archive(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
    Json(input): Json<wire_workflows::WorkflowArchive>,
) -> Result<Json<Workflow>, ServerError> {
    Ok(Json(
        s.archive_workflow(&actor, id, input.is_archived).await?,
    ))
}

pub async fn get_webhook(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
) -> Result<Json<WorkflowWebhookConfig>, ServerError> {
    Ok(Json(s.get_workflow_webhook(&actor, id).await?))
}

pub async fn enable_webhook(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
) -> Result<Json<WorkflowWebhookSecretResponse>, ServerError> {
    ensure_enabled(&s)?;
    Ok(Json(s.enable_workflow_webhook(&actor, id).await?))
}

pub async fn rotate_webhook(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
) -> Result<Json<WorkflowWebhookSecretResponse>, ServerError> {
    ensure_enabled(&s)?;
    Ok(Json(s.rotate_workflow_webhook(&actor, id).await?))
}

pub async fn disable_webhook(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
) -> Result<Json<Value>, ServerError> {
    s.disable_workflow_webhook(&actor, id).await?;
    Ok(Json(json!({"disabled":true})))
}

pub async fn webhook_deliveries(
    State(s): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<RequestId>,
    Query(q): Query<Page>,
) -> Result<Json<WorkflowPage<WorkflowWebhookDelivery>>, ServerError> {
    Ok(Json(
        s.list_workflow_webhook_deliveries(&actor, id, q.after)
            .await?,
    ))
}

pub async fn trigger_webhook(
    State(s): State<Gatehouse>,
    Path(workflow_id): Path<RequestId>,
    connect_info: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WorkflowWebhookTriggerResponse>, ServerError> {
    let bearer_token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            raw.strip_prefix("Bearer ")
                .or_else(|| raw.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let gitlab_token = header_str(&headers, "x-gitlab-token");
    let signature_256 = header_str(&headers, "x-mochiba-signature-256")
        .or_else(|| header_str(&headers, "x-hub-signature-256"));
    let event = header_str(&headers, "x-mochiba-event")
        .or_else(|| header_str(&headers, "x-github-event"))
        .or_else(|| header_str(&headers, "x-gitlab-event"))
        .or_else(|| header_str(&headers, "x-gitea-event"));
    let delivery_id = header_str(&headers, "x-mochiba-delivery")
        .or_else(|| header_str(&headers, "x-github-delivery"))
        .or_else(|| header_str(&headers, "x-gitea-delivery"))
        .or_else(|| header_str(&headers, "idempotency-key"));
    let peer_ip = connect_info.map(|axum::Extension(axum::extract::ConnectInfo(addr))| addr.ip());
    let source_bucket = webhook_source_bucket(peer_ip, &headers);
    let response = s
        .trigger_workflow_webhook(WebhookTriggerRequest {
            workflow_id,
            source_bucket,
            auth: WebhookAuthHeaders {
                bearer_token,
                gitlab_token,
                signature_256,
            },
            event,
            delivery_id,
            body: &body,
        })
        .await?;
    Ok(Json(response))
}

fn webhook_source_bucket(peer_ip: Option<std::net::IpAddr>, headers: &HeaderMap) -> String {
    let trust_proxy = std::env::var("MOCHIBA_TRUST_PROXY_HEADERS")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if trust_proxy
        && peer_ip.is_some_and(|ip| ip.is_loopback())
        && let Some(forwarded) = header_str(headers, "x-forwarded-for")
        && let Some(ip) = forwarded
            .rsplit(',')
            .map(str::trim)
            .find_map(|part| part.parse::<std::net::IpAddr>().ok())
    {
        return ip.to_string();
    }
    peer_ip.map_or_else(|| "direct".to_owned(), |ip| ip.to_string())
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}
