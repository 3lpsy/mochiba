use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use mochiba_extractors::Actor;
use mochiba_state::workers::Record;
use mochiba_state::{Gatehouse, Revision, ServerError};
use mochiba_workers::{WorkerLeases, WorkerTemplates};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wire_workers::{
    LeaseRequest, StoredWorkerTemplate, WorkerLease, WorkerTemplate, WorkerTemplateRecord,
    WorkerTemplateSource,
};

/// A list entry: the summary every user sees, plus where the template comes from.
#[derive(Serialize)]
pub struct ListedTemplate {
    #[serde(flatten)]
    summary: WorkerTemplate,
    source: WorkerTemplateSource,
    read_only: bool,
}

pub async fn templates(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Vec<ListedTemplate>>, ServerError> {
    let mut result = Vec::new();
    for (template, source) in server.worker_templates().await? {
        match server.worker_template(&actor, &template.summary.id).await {
            Ok(_) => result.push(ListedTemplate {
                summary: template.summary,
                source,
                read_only: source == WorkerTemplateSource::Static,
            }),
            Err(ServerError::Forbidden | ServerError::NotFound) => (),
            Err(err) => return Err(err),
        }
    }
    Ok(Json(result))
}

pub async fn template(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<WorkerTemplateRecord>, ServerError> {
    Ok(Json(server.worker_template_record(&actor, &id).await?))
}

pub async fn put_template(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<StoredWorkerTemplate>>,
) -> Result<Json<WorkerTemplateRecord>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    Ok(Json(
        server
            .put_worker_template(&actor, request.expected_revision, request.value)
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteQuery {
    expected_revision: u64,
}

pub async fn delete_template(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_worker_template(&actor, &id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct Page {
    after: Option<String>,
}

pub async fn leases(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(page): Query<Page>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let page = server
        .store
        .list_page("worker_slots", page.after.as_deref(), 100)
        .await?;
    let mut items = Vec::new();
    for doc in page.documents {
        let id: Uuid = serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        let (_, row): (_, Record) = server.document("worker_leases", &id.to_string()).await?;
        if row.lease.owner == actor.actor_id || actor.is_admin {
            items.push(row.lease);
        }
    }
    Ok(Json(serde_json::json!({"items":items,"next":page.next})))
}

pub async fn request(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<Uuid>,
    Json(req): Json<LeaseRequest>,
) -> Result<Json<WorkerLease>, ServerError> {
    Ok(Json(server.request_worker(&actor, id, &req).await?))
}

pub async fn release(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<Uuid>,
) -> Result<Json<WorkerLease>, ServerError> {
    Ok(Json(server.release_worker(&actor, id).await?))
}

pub async fn lease(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<Uuid>,
) -> Result<Json<WorkerLease>, ServerError> {
    let (_, row): (_, Record) = server.document("worker_leases", &id.to_string()).await?;
    if row.lease.owner != actor.actor_id && !actor.is_admin {
        return Err(ServerError::NotFound);
    }
    Ok(Json(row.lease))
}
