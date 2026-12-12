use crate::SessionSecrets as _;
use gatehouse_wire::{
    EnsureValid, HarnessKind, MAX_ACP_AGENTS, StartSessionEnvelope, is_valid_acp_agent_id,
};
use mochiba_networking::NetworkValidation as _;
use mochiba_skills::SkillService as _;
use mochiba_state::{Gatehouse, McpServerCatalog as _, Principal, Profile, ServerError};
use std::{
    future::Future,
    path::{Component, Path},
};

pub trait SessionPolicy {
    fn put_profile(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        profile: Profile,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl SessionPolicy for Gatehouse {
    async fn put_profile(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        profile: Profile,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        let _guard = self.mutation.lock().await;
        profile
            .id
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        if profile.name.trim().is_empty()
            || profile.name.len() > 256
            || profile.name.chars().any(char::is_control)
        {
            return Err(ServerError::Invalid);
        }
        profile
            .execution
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        profile
            .runtime
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        profile
            .agent_tools
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        if !profile
            .allowed_actions
            .contains(&gatehouse_wire::SessionAction::Start)
            || profile.max_sessions == 0
            || profile.max_sessions > 64
            || profile.allowed_actions.is_empty()
            || profile.approval_policies.is_empty()
            || profile.harnesses.is_empty()
            || profile.workspace_roots.is_empty()
            || profile.workspace_roots.len() > 32
            || profile
                .workspace_roots
                .iter()
                .any(|path| !is_absolute_clean(path))
        {
            return Err(ServerError::Invalid);
        }
        for asset in &profile.assets {
            if asset.placement == gatehouse_wire::AssetPlacement::Harness {
                return Err(ServerError::Invalid);
            }
            asset.ensure_valid().map_err(|_| ServerError::Invalid)?;
        }
        self.ensure_profile_skills(&profile).await?;
        self.ensure_profile_mcp_servers(&profile).await?;
        if profile.acp_agent_ids.len() > MAX_ACP_AGENTS
            || profile
                .acp_agent_ids
                .iter()
                .any(|id| !is_valid_acp_agent_id(id))
            || (profile.harnesses.contains(&HarnessKind::Acp) && profile.acp_agent_ids.is_empty())
        {
            return Err(ServerError::Invalid);
        }
        if !self.is_network_access_narrowing(revision, &profile).await? {
            self.ensure_profile_network(&profile).await?;
        }
        self.ensure_profile_secrets(actor, &profile).await?;
        self.save("profiles", &profile.id.to_string(), revision, &profile)
            .await
    }
}

fn is_absolute_clean(path: &str) -> bool {
    path.len() <= 4096
        && !path.contains('\0')
        && Path::new(path).is_absolute()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}
pub fn ensure_profile(
    profile: &Profile,
    envelope: &StartSessionEnvelope,
) -> Result<(), ServerError> {
    ensure_profile_with_shared_workspace(profile, envelope, None)
}

pub fn ensure_profile_with_binding(
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    binding: Option<&gatehouse_wire::WorkspaceBinding>,
) -> Result<(), ServerError> {
    let shared_path = binding
        .filter(|value| value.storage_id.is_some())
        .map(|value| value.path.as_str());
    ensure_profile_with_shared_workspace(profile, envelope, shared_path)
}

pub(crate) fn ensure_profile_policy(
    profile: &Profile,
    envelope: &StartSessionEnvelope,
) -> Result<(), ServerError> {
    let request = &envelope.request;
    if !profile.enabled
        || !profile.harnesses.contains(&request.harness)
        || profile.execution != request.execution
        || !profile
            .runtime
            .required
            .is_subset(&request.options.runtime.required)
        || profile.runtime.network != request.options.runtime.network
        || !request.allowed_actions.is_subset(&profile.allowed_actions)
        || !profile
            .approval_policies
            .contains(&request.options.approval_policy)
        || !request
            .options
            .allowed_approval_policies
            .is_subset(&profile.approval_policies)
        || request.assets != profile.assets
    {
        return Err(ServerError::Forbidden);
    }
    if request.harness == HarnessKind::Acp
        && !request
            .options
            .acp_agent_id
            .as_deref()
            .is_some_and(|id| profile.acp_agent_ids.contains(id))
    {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

pub fn ensure_profile_with_shared_workspace(
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    shared_workspace_path: Option<&str>,
) -> Result<(), ServerError> {
    ensure_profile_policy(profile, envelope)?;
    let request = &envelope.request;
    if let Some(bound_path) = shared_workspace_path {
        if !is_absolute_clean(&request.workspace)
            || request.workspace != bound_path
            || !request.options.additional_directories.is_empty()
        {
            return Err(ServerError::Forbidden);
        }
        return Ok(());
    }
    for path in std::iter::once(&request.workspace).chain(&request.options.additional_directories) {
        if !is_absolute_clean(path)
            || !profile
                .workspace_roots
                .iter()
                .any(|root| Path::new(path).starts_with(root))
        {
            return Err(ServerError::Forbidden);
        }
    }
    Ok(())
}
