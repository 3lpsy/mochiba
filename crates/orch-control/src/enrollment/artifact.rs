use crate::IdentityConnector;
use gatehouse_wire::WorkspaceGitArtifact;
use orch_workspace_git::{GitError, Limits, Snapshot, WorkspaceArtifactSource};
use std::{path::Path, sync::Arc};

pub struct RemoteWorkspaceArtifacts {
    connector: Arc<IdentityConnector>,
}
impl RemoteWorkspaceArtifacts {
    pub fn new(connector: Arc<IdentityConnector>) -> Self {
        Self { connector }
    }
}
#[async_trait::async_trait]
impl WorkspaceArtifactSource for RemoteWorkspaceArtifacts {
    async fn download(
        &self,
        artifact: &WorkspaceGitArtifact,
        root: &Path,
        limits: &Limits,
    ) -> Result<Snapshot, GitError> {
        self.connector
            .download_artifact(artifact, root, limits)
            .await
    }
}

#[async_trait::async_trait]
impl orch_workspace_git::WorkspaceCredentialSource for RemoteWorkspaceArtifacts {
    async fn resolve(
        &self,
        binding: &gatehouse_wire::WorkspaceBinding,
        repository: &orch_workspace_git::Repository,
    ) -> Result<orch_workspace_git::GitCredentials, GitError> {
        if binding
            .git
            .as_ref()
            .is_none_or(|source| source.repository != repository.as_str())
        {
            return Err(GitError::CredentialDenied);
        }
        self.connector.workspace_git_credentials(binding).await
    }
}
