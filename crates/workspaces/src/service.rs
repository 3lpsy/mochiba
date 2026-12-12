use super::access::ensure_manage;
use crate::access::{ensure_workspace_references, is_workspace_visible};
use gatehouse_workspace::{Durability, PromoteWorkspace, Workspace};
use mochiba_state::{Gatehouse, Principal, ServerError, Versioned};
use std::future::Future;

pub trait WorkspaceService {
    fn put_workspace(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        workspace: Workspace,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn workspace(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Versioned<Workspace>, ServerError>> + Send;
    fn workspaces(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<Versioned<Workspace>>, ServerError>> + Send;
    /// Keep the same workspace identity and physical placement when retaining scratch files.
    fn promote_workspace(
        &self,
        actor: &Principal,
        id: &str,
        request: PromoteWorkspace,
    ) -> impl Future<Output = Result<Versioned<Workspace>, ServerError>> + Send;
}

impl WorkspaceService for Gatehouse {
    async fn put_workspace(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        workspace: Workspace,
    ) -> Result<(), ServerError> {
        workspace.ensure_valid().map_err(|_| ServerError::Invalid)?;
        ensure_manage(actor, &workspace)?;
        let _guard = self.mutation.lock().await;
        let current = self.store.get("workspaces", &workspace.id).await?;
        if current.as_ref().map(|d| d.revision) != revision {
            return Err(ServerError::Conflict);
        }
        let mut is_narrowing = false;
        if let Some(current) = current {
            let previous: Workspace =
                serde_json::from_value(current.value).map_err(|_| ServerError::Unavailable)?;
            ensure_manage(actor, &previous)?;
            if previous.owner_id != workspace.owner_id {
                return Err(ServerError::Forbidden);
            }
            if previous.source != workspace.source
                || previous.placement != workspace.placement
                || previous.durability != workspace.durability
            {
                return Err(ServerError::Conflict);
            }
            if self
                .store
                .get("worktree_origins", &workspace.id)
                .await?
                .is_some()
                && (workspace.allowed_profiles != previous.allowed_profiles
                    || workspace.access != gatehouse_workspace::WorkspaceAccess::default())
            {
                return Err(ServerError::Forbidden);
            }
            is_narrowing = is_access_narrowing(&previous, &workspace);
        }
        if !is_narrowing {
            ensure_workspace_references(self, actor, &workspace).await?;
        }
        self.save("workspaces", &workspace.id, revision, &workspace)
            .await
    }
    async fn workspace(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Versioned<Workspace>, ServerError> {
        mochiba_state::service::ensure_name(id)?;
        let (doc, value): (_, Workspace) = self.document("workspaces", id).await?;
        if !is_workspace_visible(self, actor, &value).await? {
            return Err(ServerError::NotFound);
        }
        Ok(Versioned {
            revision: doc.revision,
            value,
        })
    }
    async fn workspaces(
        &self,
        actor: &Principal,
    ) -> Result<Vec<Versioned<Workspace>>, ServerError> {
        let mut after = None;
        let mut values = Vec::new();
        loop {
            let page = self
                .store
                .list_page("workspaces", after.as_deref(), 100)
                .await?;
            for doc in page.documents {
                let value: Workspace =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                if is_workspace_visible(self, actor, &value).await? {
                    values.push(Versioned {
                        revision: doc.revision,
                        value,
                    });
                }
                if values.len() > 1000 {
                    return Err(ServerError::Unavailable);
                }
            }
            after = page.next;
            if after.is_none() {
                return Ok(values);
            }
        }
    }
    async fn promote_workspace(
        &self,
        actor: &Principal,
        id: &str,
        request: PromoteWorkspace,
    ) -> Result<Versioned<Workspace>, ServerError> {
        let _guard = self.mutation.lock().await;
        let current = self.workspace(actor, id).await?;
        ensure_manage(actor, &current.value)?;
        if current.revision != request.expected_revision
            || current.value.durability != Durability::Scratch
        {
            return Err(ServerError::Conflict);
        }
        let value = Workspace {
            label: request.label,
            durability: Durability::Persistent,
            ..current.value
        };
        value.ensure_valid().map_err(|_| ServerError::Invalid)?;
        ensure_workspace_references(self, actor, &value).await?;
        self.save("workspaces", id, Some(current.revision), &value)
            .await?;
        self.workspace(actor, id).await
    }
}

fn is_access_narrowing(previous: &Workspace, next: &Workspace) -> bool {
    (previous.enabled || !next.enabled)
        && next.allowed_profiles.is_subset(&previous.allowed_profiles)
        && next.access.users.is_subset(&previous.access.users)
        && next.access.teams.is_subset(&previous.access.teams)
        && next.transfer == previous.transfer
}
