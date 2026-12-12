use crate::access::{ensure_manage, is_workspace_visible};
use gatehouse_store::Change;
use gatehouse_workspace::Workspace;
use mochiba_state::{Gatehouse, Principal, ServerError, references::is_any_document};
use std::future::Future;

pub trait WorkspaceRemoval {
    /// Deletes a workspace that holds no data: one never placed on a machine and the parent of
    /// no worktree. A placed workspace answers `Conflict`.
    fn delete_workspace(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkspaceRemoval for Gatehouse {
    async fn delete_workspace(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        mochiba_state::ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        let (document, workspace): (_, Workspace) = self.document("workspaces", id).await?;
        if !is_workspace_visible(self, actor, &workspace).await? {
            return Err(ServerError::NotFound);
        }
        ensure_manage(actor, &workspace)?;
        if document.revision != revision || is_held(self, id).await? {
            return Err(ServerError::Conflict);
        }
        let mut changes = vec![tombstone("workspaces", id, revision)];
        for kind in ["worktree_origins", "workspace_git_pins"] {
            if let Some(row) = self.store.get(kind, id).await? {
                changes.push(tombstone(kind, id, row.revision));
            }
        }
        self.store.apply(changes).await?;
        self.changed.notify_waiters();
        tracing::info!(target: "gatehouse_server::workspaces", workspace_id = id, actor_id = %actor.actor_id, "workspace deleted");
        Ok(())
    }
}

/// Every session binding needs a placement, so a placement covers live sessions too.
async fn is_held(server: &Gatehouse, id: &str) -> Result<bool, ServerError> {
    Ok(server
        .store
        .get("workspace_placements", id)
        .await?
        .is_some()
        || is_any_document(server, "worktree_origins", |v| {
            v.get("parent").and_then(serde_json::Value::as_str) == Some(id)
        })
        .await?)
}

fn tombstone(kind: &str, id: &str, revision: u64) -> Change {
    Change {
        kind: kind.into(),
        id: id.into(),
        expected_revision: Some(revision),
        value: None,
    }
}
