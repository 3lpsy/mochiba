use crate::{GitError, Limits, Snapshot};
use gatehouse_wire::WorkspaceGitArtifact;
use std::path::Path;

#[async_trait::async_trait]
pub trait WorkspaceArtifactSource: Send + Sync {
    /// Download through the enrolled controller, verify the pinned manifest, and retain only private files.
    async fn download(
        &self,
        artifact: &WorkspaceGitArtifact,
        private_cache_root: &Path,
        limits: &Limits,
    ) -> Result<Snapshot, GitError>;
}
