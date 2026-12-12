use crate::{ApiError, Client};
use serde::Deserialize;
use uuid::Uuid;
use wire_workers::{LeaseRequest, WorkerLease, WorkerTemplate};

#[derive(Deserialize)]
pub struct LeasePage {
    pub items: Vec<WorkerLease>,
    pub next: Option<String>,
}

impl Client {
    pub async fn worker_templates(&self) -> Result<Vec<WorkerTemplate>, ApiError> {
        self.get("/api/v1/worker-templates").await
    }
    pub async fn active_workers(&self, after: Option<&str>) -> Result<LeasePage, ApiError> {
        self.get(&crate::request::after("/api/v1/worker-leases", after))
            .await
    }
    pub async fn worker(&self, id: Uuid) -> Result<WorkerLease, ApiError> {
        self.get(&format!("/api/v1/worker-leases/{id}")).await
    }
    pub async fn request_worker(
        &self,
        id: Uuid,
        template_id: String,
    ) -> Result<WorkerLease, ApiError> {
        self.put(
            &format!("/api/v1/worker-leases/{id}"),
            &LeaseRequest {
                template_id,
                session_id: None,
            },
        )
        .await
    }
    pub async fn request_session_worker(
        &self,
        session: gatehouse_wire::SessionId,
        template_id: String,
    ) -> Result<WorkerLease, ApiError> {
        self.put(
            &format!("/api/v1/worker-leases/{session}"),
            &LeaseRequest {
                template_id,
                session_id: Some(session),
            },
        )
        .await
    }
    pub async fn release_worker(&self, id: Uuid) -> Result<WorkerLease, ApiError> {
        self.delete(&format!("/api/v1/worker-leases/{id}")).await
    }
}
