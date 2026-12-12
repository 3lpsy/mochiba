use crate::{ApiError, Client, Revision, Versioned};
use gatehouse_workspace::{CloneWorkspaceRequest, PromoteWorkspace, Workspace};
impl Client {
    pub async fn clone_workspace(
        &self,
        request: &CloneWorkspaceRequest,
    ) -> Result<Versioned<Workspace>, ApiError> {
        self.post("/api/v1/workspaces/clone", request).await
    }

    pub async fn create_worktree(
        &self,
        parent: &str,
        request: &gatehouse_workspace::CreateWorktree,
    ) -> Result<Workspace, ApiError> {
        self.post(
            &format!(
                "/api/v1/workspaces/{}/worktrees",
                crate::request::segment(parent)?
            ),
            request,
        )
        .await
    }

    pub async fn workspaces(&self) -> Result<Vec<Versioned<Workspace>>, ApiError> {
        self.get("/api/v1/workspaces").await
    }
    pub async fn workspace(&self, id: &str) -> Result<Versioned<Workspace>, ApiError> {
        self.get(&format!(
            "/api/v1/workspaces/{}",
            crate::request::segment(id)?
        ))
        .await
    }
    pub async fn put_workspace(
        &self,
        request: &Revision<Workspace>,
    ) -> Result<Versioned<Workspace>, ApiError> {
        self.put(
            &format!(
                "/api/v1/workspaces/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }
    pub async fn promote_workspace(
        &self,
        id: &str,
        request: &PromoteWorkspace,
    ) -> Result<Versioned<Workspace>, ApiError> {
        self.post(
            &format!(
                "/api/v1/workspaces/{}/promote",
                crate::request::segment(id)?
            ),
            request,
        )
        .await
    }
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceStart {
    pub expected_revision: u64,
    pub envelope: gatehouse_wire::StartSessionEnvelope,
    pub account_id: Option<String>,
    #[serde(default)]
    pub credentials: Vec<crate::LeaseRequest>,
}
impl Client {
    pub async fn start_workspace(
        &self,
        id: &str,
        request: &WorkspaceStart,
    ) -> Result<crate::Accepted, ApiError> {
        self.post(
            &format!(
                "/api/v1/workspaces/{}/sessions",
                crate::request::segment(id)?
            ),
            request,
        )
        .await
    }
}
impl Client {
    pub async fn session_workspace(
        &self,
        id: gatehouse_wire::SessionId,
    ) -> Result<Option<Versioned<Workspace>>, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}/workspace")).await
    }
}
impl Client {
    pub async fn workspace_placement(
        &self,
        id: &str,
    ) -> Result<Option<gatehouse_workspace::WorkspacePlacement>, ApiError> {
        self.get(&format!(
            "/api/v1/workspaces/{}/placement",
            crate::request::segment(id)?
        ))
        .await
    }
}
