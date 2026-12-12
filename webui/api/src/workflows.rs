use crate::{ApiError, Client};
use gatehouse_wire::RequestId;
use wire_workflows::{
    SaveWorkflow, Workflow, WorkflowArchive, WorkflowPage, WorkflowPause, WorkflowRun,
    WorkflowWebhookConfig, WorkflowWebhookDelivery, WorkflowWebhookSecretResponse,
};

impl Client {
    pub async fn workflows_enabled(&self) -> Result<bool, ApiError> {
        self.get("/api/v1/workflows/enabled").await
    }
    pub async fn workflows(
        &self,
        after: Option<RequestId>,
        archived: bool,
    ) -> Result<WorkflowPage<Workflow>, ApiError> {
        let mut path = format!("/api/v1/workflows?archived={archived}");
        if let Some(id) = after {
            use std::fmt::Write;
            let _ = write!(path, "&after={id}");
        }
        self.get(&path).await
    }
    pub async fn save_workflow(
        &self,
        id: RequestId,
        value: &SaveWorkflow,
    ) -> Result<Workflow, ApiError> {
        self.put(&format!("/api/v1/workflows/{id}"), value).await
    }
    pub async fn pause_workflow(
        &self,
        id: RequestId,
        is_paused: bool,
    ) -> Result<Workflow, ApiError> {
        self.put(
            &format!("/api/v1/workflows/{id}/pause"),
            &WorkflowPause { is_paused },
        )
        .await
    }
    pub async fn archive_workflow(
        &self,
        id: RequestId,
        is_archived: bool,
    ) -> Result<Workflow, ApiError> {
        self.put(
            &format!("/api/v1/workflows/{id}/archive"),
            &WorkflowArchive { is_archived },
        )
        .await
    }
    pub async fn run_workflow(
        &self,
        id: RequestId,
        request: RequestId,
    ) -> Result<WorkflowRun, ApiError> {
        self.put(&format!("/api/v1/workflows/{id}/runs/{request}"), &())
            .await
    }
    pub async fn workflow_runs(
        &self,
        id: RequestId,
        after: Option<RequestId>,
    ) -> Result<WorkflowPage<WorkflowRun>, ApiError> {
        self.get(&crate::request::after(
            &format!("/api/v1/workflows/{id}/runs"),
            after.map(|i| i.to_string()).as_deref(),
        ))
        .await
    }
    pub async fn cancel_workflow(
        &self,
        id: RequestId,
        run: RequestId,
    ) -> Result<WorkflowRun, ApiError> {
        self.delete(&format!("/api/v1/workflows/{id}/runs/{run}"))
            .await
    }
    pub async fn workflow_webhook(&self, id: RequestId) -> Result<WorkflowWebhookConfig, ApiError> {
        self.get(&format!("/api/v1/workflows/{id}/webhook")).await
    }
    pub async fn enable_workflow_webhook(
        &self,
        id: RequestId,
    ) -> Result<WorkflowWebhookSecretResponse, ApiError> {
        self.request(
            "POST",
            &format!("/api/v1/workflows/{id}/webhook"),
            None,
            true,
        )
        .await
    }
    pub async fn rotate_workflow_webhook(
        &self,
        id: RequestId,
    ) -> Result<WorkflowWebhookSecretResponse, ApiError> {
        self.request(
            "POST",
            &format!("/api/v1/workflows/{id}/webhook/rotate"),
            None,
            true,
        )
        .await
    }
    pub async fn disable_workflow_webhook(&self, id: RequestId) -> Result<(), ApiError> {
        let _: serde_json::Value = self
            .delete(&format!("/api/v1/workflows/{id}/webhook"))
            .await?;
        Ok(())
    }
    pub async fn workflow_webhook_deliveries(
        &self,
        id: RequestId,
        after: Option<RequestId>,
    ) -> Result<WorkflowPage<WorkflowWebhookDelivery>, ApiError> {
        self.get(&crate::request::after(
            &format!("/api/v1/workflows/{id}/webhook/deliveries"),
            after.map(|i| i.to_string()).as_deref(),
        ))
        .await
    }
}
