use gatehouse_wire::{RequestId, SessionId};
use mochiba_state::Gatehouse;
use std::future::Future;

pub trait WorkspaceArtifactsCache {
    fn release_workspace_artifact(
        &self,
        session: SessionId,
        artifact: Option<RequestId>,
    ) -> impl Future<Output = ()> + Send;
}

impl WorkspaceArtifactsCache for Gatehouse {
    async fn release_workspace_artifact(&self, session: SessionId, artifact: Option<RequestId>) {
        if let Some(cache) = &self.workspace_artifacts {
            let mut entries = cache.entries.lock().await;
            if entries.get(&session).is_some_and(|entry| {
                artifact.is_none()
                    || entry
                        .descriptor
                        .as_ref()
                        .is_some_and(|d| Some(d.artifact_id) == artifact)
            }) {
                entries.remove(&session);
            }
        }
    }
}
