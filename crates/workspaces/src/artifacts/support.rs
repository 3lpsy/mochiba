use crate::{
    WorkspaceService as _,
    access::is_workspace_user,
    artifacts::{
        dynamic_origin::{is_dynamic_git_origin_allowed, is_static_forge_origin_allowed},
        support_credentials::workspace_git_credential_profiles,
    },
};
use gatehouse_workspace::WorkspaceSource;
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;

#[derive(serde::Serialize)]
pub struct GitSupport {
    pub can_use: bool,
    pub git_credential_profiles: Option<Vec<gatehouse_wire::ProfileId>>,
    pub gatehouse: bool,
    pub has_ready_placement: bool,
    pub placement_machine_id: Option<String>,
    pub placement_storage_id: Option<String>,
}
pub trait WorkspaceArtifactsSupport {
    fn workspace_git_support(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<GitSupport, ServerError>> + Send;
}

impl WorkspaceArtifactsSupport for Gatehouse {
    async fn workspace_git_support(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<GitSupport, ServerError> {
        let workspace = self.workspace(actor, id).await?.value;
        let gatehouse = if let WorkspaceSource::Git {
            repository,
            ssh_known_hosts,
            ..
        } = &workspace.source
        {
            let static_ok =
                gatehouse_wire::workspace_git_origin(repository, false).is_ok_and(|origin| {
                    self.workspace_artifacts.as_ref().is_some_and(|cache| {
                        cache.origins.contains(&origin)
                            && (!origin.starts_with("ssh://")
                                || ssh_known_hosts.is_some()
                                || cache.ssh_known_hosts_origins.contains(&origin))
                    })
                });
            static_ok
                || (self.workspace_artifacts.is_some()
                    && (is_static_forge_origin_allowed(
                        self,
                        actor.actor_id,
                        &workspace.allowed_profiles,
                        repository,
                    ) || is_dynamic_git_origin_allowed(
                        self,
                        actor.actor_id,
                        &workspace.allowed_profiles,
                        repository,
                    )
                    .await?))
        } else {
            false
        };
        let placement = self.store.get("workspace_placements", id).await?;
        let has_ready_placement = placement.as_ref().is_some_and(|stored| {
            stored.value["is_ready"] == true
                && stored.value["placement"]["checked_out_commit"].is_string()
        });
        let placement_machine_id = placement
            .as_ref()
            .and_then(|stored| stored.value["placement"]["machine_id"].as_str())
            .map(str::to_owned);
        let placement_storage_id = placement
            .as_ref()
            .and_then(|stored| stored.value["placement"]["storage_id"].as_str())
            .map(str::to_owned);
        let can_use = workspace.enabled && is_workspace_user(self, actor, &workspace).await?;
        let git_credential_profiles =
            workspace_git_credential_profiles(self, actor, &workspace, has_ready_placement).await?;
        Ok(GitSupport {
            can_use,
            git_credential_profiles,
            gatehouse,
            has_ready_placement,
            placement_machine_id,
            placement_storage_id,
        })
    }
}
