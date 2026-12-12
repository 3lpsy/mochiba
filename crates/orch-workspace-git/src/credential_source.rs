use crate::{GitCredentials, GitError, Repository};
use gatehouse_wire::WorkspaceBinding;

#[async_trait::async_trait]
pub trait WorkspaceCredentialSource: Send + Sync {
    /// Redeem only the repository credential bound to a trusted workspace assignment.
    async fn resolve(
        &self,
        binding: &WorkspaceBinding,
        repository: &Repository,
    ) -> Result<GitCredentials, GitError>;
}
