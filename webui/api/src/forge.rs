use crate::{ApiError, Client, Revision};
use gatehouse_wire::{
    ForgeSubmission, GitConnectionInput, GitConnectionRecord, PublishRepositoryRequest,
    PublishRepositoryResponse, PullRequests, PullReview, SessionId,
};
impl Client {
    pub async fn git_connections(&self) -> Result<Vec<GitConnectionRecord>, ApiError> {
        self.get("/api/v1/git-connections").await
    }

    pub async fn git_connection(&self, id: &str) -> Result<GitConnectionRecord, ApiError> {
        self.get(&format!(
            "/api/v1/git-connections/{}",
            crate::request::segment(id)?
        ))
        .await
    }

    pub async fn put_git_connection(
        &self,
        request: &Revision<GitConnectionInput>,
    ) -> Result<GitConnectionRecord, ApiError> {
        self.put(
            &format!(
                "/api/v1/git-connections/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }

    pub async fn delete_git_connection(
        &self,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ApiError> {
        let _: serde_json::Value = self
            .delete(&format!(
                "/api/v1/git-connections/{}?expected_revision={expected_revision}",
                crate::request::segment(id)?
            ))
            .await?;
        Ok(())
    }

    pub async fn publish_repository(
        &self,
        id: SessionId,
        request: &PublishRepositoryRequest,
    ) -> Result<PublishRepositoryResponse, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{id}/source-control/publish"),
            request,
        )
        .await
    }

    pub async fn forge_pull(
        &self,
        id: SessionId,
        number: u64,
    ) -> Result<gatehouse_wire::PullRequest, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}/git/pulls/{number}/summary"))
            .await
    }

    pub async fn forge_pulls(&self, id: SessionId, page: u32) -> Result<PullRequests, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}/git/pulls?page={page}"))
            .await
    }
    pub async fn forge_review(
        &self,
        id: SessionId,
        number: u64,
        head: &str,
        page: u32,
        file: Option<&str>,
    ) -> Result<PullReview, ApiError> {
        let suffix = file
            .map(|p| {
                format!(
                    "&{}",
                    url::form_urlencoded::Serializer::new(String::new())
                        .append_pair("path", p)
                        .finish()
                )
            })
            .unwrap_or_default();
        self.get(&format!(
            "/api/v1/sessions/{id}/git/pulls/{number}?page={page}&head={head}{suffix}"
        ))
        .await
    }
    pub async fn forge_action(
        &self,
        id: SessionId,
        request: &ForgeSubmission,
    ) -> Result<(), ApiError> {
        self.post(&format!("/api/v1/sessions/{id}/git/actions"), request)
            .await
    }
}
