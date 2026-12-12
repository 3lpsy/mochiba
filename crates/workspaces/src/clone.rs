use crate::WorkspaceService as _;
use gatehouse_wire::{EnsureValid, is_git_ref};
use gatehouse_workspace::{CloneWorkspaceRequest, Workspace, WorkspaceAccess, WorkspaceSource};
use mochiba_state::{
    Gatehouse, Principal, ServerError, StoredGitConnection, Versioned, service::ensure_name,
};
use std::{collections::BTreeSet, future::Future};

pub trait WorkspaceClone {
    fn clone_workspace(
        &self,
        actor: &Principal,
        request: CloneWorkspaceRequest,
    ) -> impl Future<Output = Result<Versioned<Workspace>, ServerError>> + Send;
}

impl WorkspaceClone for Gatehouse {
    async fn clone_workspace(
        &self,
        actor: &Principal,
        request: CloneWorkspaceRequest,
    ) -> Result<Versioned<Workspace>, ServerError> {
        if request.request_id.ensure_valid().is_err()
            || !is_git_ref(&request.branch)
            || request.branch == "HEAD"
            || request.branch.starts_with("refs/")
        {
            return Err(ServerError::Invalid);
        }
        ensure_name(&request.connection_id)?;
        let (repository, credential_id, default_label) =
            resolve_connection(self, actor, &request).await?;
        let label = match request.label {
            Some(ref custom) if !custom.trim().is_empty() => custom.trim().to_owned(),
            _ => default_label,
        };
        let workspace_id = format!("clone-{}", request.request_id);
        let workspace = Workspace {
            id: workspace_id.clone(),
            label,
            owner_id: actor.actor_id,
            enabled: true,
            allowed_profiles: BTreeSet::from([request.profile_id]),
            access: WorkspaceAccess::default(),
            source: WorkspaceSource::Git {
                repository,
                reference: request.branch,
                credential_id,
                acquisition: request.acquisition,
                ssh_known_hosts: None,
                ca_pem: None,
            },
            durability: request.durability,
            placement: request.placement,
            transfer: gatehouse_workspace::TransferPolicy::default(),
        };
        workspace.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if let Some(doc) = self.store.get("workspaces", &workspace_id).await? {
            let existing: Workspace =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if existing == workspace {
                return Ok(Versioned {
                    revision: doc.revision,
                    value: existing,
                });
            }
            return Err(ServerError::Conflict);
        }
        self.put_workspace(actor, None, workspace).await?;
        self.workspace(actor, &workspace_id).await
    }
}

async fn resolve_connection(
    server: &Gatehouse,
    actor: &Principal,
    request: &CloneWorkspaceRequest,
) -> Result<(String, Option<String>, String), ServerError> {
    if let Some(doc) = server
        .store
        .get("git_connections", &request.connection_id)
        .await?
    {
        let stored: StoredGitConnection =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if stored.actor != actor.actor_id {
            return Err(ServerError::NotFound);
        }
        if !stored.enabled || stored.profile != request.profile_id {
            return Err(ServerError::Forbidden);
        }
        let cred = stored.push_credential_id.or(stored.api_credential_id);
        return Ok((stored.repository, cred, stored.label));
    }
    if let Some(conn) = server.forges.find_by_id(&request.connection_id) {
        if conn.actor != actor.actor_id {
            return Err(ServerError::NotFound);
        }
        if conn.profile != request.profile_id {
            return Err(ServerError::Forbidden);
        }
        return Ok((conn.repository.clone(), None, conn.repository.clone()));
    }
    Err(ServerError::NotFound)
}
