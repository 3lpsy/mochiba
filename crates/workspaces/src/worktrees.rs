use crate::{
    WorkspaceAdmissionService as _, WorkspaceService as _,
    access::{ensure_workspace_references, is_workspace_user},
};
use gatehouse_wire::{ActorId, EnsureValid, GitWorktree, ProfileId, is_git_ref};
use gatehouse_workspace::{
    CreateWorktree, Durability, Workspace, WorkspaceAccess, WorkspaceSource,
};
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError,
    service::{change, digest},
};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize, PartialEq)]
struct Origin {
    parent: String,
    actor: ActorId,
    request: CreateWorktree,
}

pub trait WorkspaceWorktrees {
    fn create_worktree(
        &self,
        actor: &Principal,
        parent: &str,
        request: CreateWorktree,
    ) -> impl Future<Output = Result<Workspace, ServerError>> + Send;
}

impl WorkspaceWorktrees for Gatehouse {
    async fn create_worktree(
        &self,
        actor: &Principal,
        parent: &str,
        request: CreateWorktree,
    ) -> Result<Workspace, ServerError> {
        request
            .id
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        if !is_git_ref(&request.branch)
            || request.branch == "HEAD"
            || request.branch.starts_with("refs/")
            || request.branch.len() > 128
            || request.base.as_deref().is_some_and(|v| !is_git_ref(v))
        {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (_, profile): (_, Profile) = self
            .document("profiles", &request.profile_id.to_string())
            .await?;
        let mut workspace = self.ensure_workspace_use(actor, parent, &profile).await?;
        if self.store.get("worktree_origins", parent).await?.is_some() {
            return Err(ServerError::Conflict);
        }
        if matches!(
            workspace.placement,
            gatehouse_workspace::PlacementPolicy::SharedStorage { .. }
        ) {
            return Err(ServerError::Unavailable);
        }
        let WorkspaceSource::Git { reference, .. } = &mut workspace.source else {
            return Err(ServerError::Invalid);
        };
        let id = format!("wt-{}", request.id);
        let origin = Origin {
            parent: parent.into(),
            actor: actor.actor_id,
            request,
        };
        if let Some(row) = self.store.get("worktree_origins", &id).await? {
            let previous: Origin =
                serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
            return if origin == previous {
                Ok(self.workspace(actor, &id).await?.value)
            } else {
                Err(ServerError::Conflict)
            };
        }
        if let Some(base) = &origin.request.base {
            reference.clone_from(base);
        }
        workspace.id = id.clone();
        workspace.owner_id = actor.actor_id;
        workspace.label = origin.request.branch.clone();
        workspace.durability = Durability::Scratch;
        workspace.access = WorkspaceAccess::default();
        workspace.allowed_profiles = [profile.id].into();
        if let gatehouse_workspace::PlacementPolicy::Eligible { machine_ids } =
            &mut workspace.placement
        {
            let mut eligible = std::collections::BTreeSet::new();
            for machine in machine_ids.iter() {
                let (_, row): (_, mochiba_state::Machine) =
                    self.document("machines", machine).await?;
                if row.profile_id == profile.id {
                    eligible.insert(machine.clone());
                }
            }
            if !machine_ids.is_empty() && eligible.is_empty() {
                return Err(ServerError::Forbidden);
            }
            *machine_ids = eligible;
        }
        workspace.ensure_valid().map_err(|_| ServerError::Invalid)?;
        ensure_workspace_references(self, actor, &workspace).await?;
        self.store
            .apply(vec![
                change("worktree_origins", &id, None, &origin)?,
                change("workspaces", &id, None, &workspace)?,
            ])
            .await?;
        Ok(workspace)
    }
}
pub(super) async fn git_worktree(
    server: &Gatehouse,
    id: &str,
    actor: ActorId,
    profile: ProfileId,
    repository: &str,
) -> Result<Option<GitWorktree>, ServerError> {
    let Some(row) = server.store.get("worktree_origins", id).await? else {
        return Ok(None);
    };
    let origin: Origin = serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
    if actor != origin.actor || profile != origin.request.profile_id {
        return Err(ServerError::Forbidden);
    }
    let pool = digest(
        &serde_json::to_vec(&(actor, profile, origin.parent, repository))
            .map_err(|_| ServerError::Unavailable)?,
    );
    Ok(Some(GitWorktree {
        pool,
        branch: origin.request.branch,
    }))
}

pub(super) async fn ensure_worktree_origin(
    server: &Gatehouse,
    actor: &Principal,
    id: &str,
    profile: &Profile,
) -> Result<(), ServerError> {
    if let Some(row) = server.store.get("worktree_origins", id).await? {
        let origin: Origin =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        let parent = server.workspace(actor, &origin.parent).await?.value;
        if actor.actor_id != origin.actor
            || origin.request.profile_id != profile.id
            || !parent.enabled
            || !parent.allowed_profiles.contains(&profile.id)
            || !is_workspace_user(server, actor, &parent).await?
        {
            return Err(ServerError::Forbidden);
        }
    }
    Ok(())
}
