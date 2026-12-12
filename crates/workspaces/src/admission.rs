use super::launch::WorkspaceStart;
use crate::{
    WorkspaceBindings as _, WorkspaceService as _,
    access::is_workspace_user,
    admission_checks::{
        ensure_placement_machine, ensure_placement_storage, ensure_unmanaged_paths,
    },
    bindings::{ensure_workspace_writer, reserve_workspace_writer},
    git::configure_workspace_git,
    placement::workspace_placement,
    worktrees::ensure_worktree_origin,
};
use gatehouse_store::Change;
use gatehouse_wire::{StartSessionEnvelope, WorkspaceBinding};
use gatehouse_workspace::{Workspace, WorkspaceSource};
use mochiba_networking::NetworkValidation as _;
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError, service::change};
use std::future::Future;

pub struct WorkspaceAdmission {
    pub machine_id: String,
    pub binding: Option<WorkspaceBinding>,
    pub changes: Vec<Change>,
}
pub trait WorkspaceAdmissionService {
    fn prepare_workspace_admission(
        &self,
        actor: &Principal,
        profile: &Profile,
        envelope: &mut StartSessionEnvelope,
        machine: &str,
        requested: Option<&WorkspaceStart>,
    ) -> impl Future<Output = Result<WorkspaceAdmission, ServerError>> + Send;
    fn ensure_workspace_use(
        &self,
        actor: &Principal,
        id: &str,
        profile: &Profile,
    ) -> impl Future<Output = Result<Workspace, ServerError>> + Send;
}

impl WorkspaceAdmissionService for Gatehouse {
    #[allow(clippy::too_many_lines)]
    async fn prepare_workspace_admission(
        &self,
        actor: &Principal,
        profile: &Profile,
        envelope: &mut StartSessionEnvelope,
        machine: &str,
        requested: Option<&WorkspaceStart>,
    ) -> Result<WorkspaceAdmission, ServerError> {
        if requested.is_some() && !envelope.request.options.additional_directories.is_empty() {
            return Err(ServerError::Invalid);
        }
        self.ensure_session_not_ending(envelope.request.session_id)
            .await?;
        let prior = self
            .workspace_session_binding(envelope.request.session_id)
            .await?;
        let inherited = match self
            .continuation_parent(envelope.request.session_id)
            .await?
        {
            Some(parent) => self.workspace_session_binding(parent).await?,
            None => None,
        };
        if let Some(binding) = prior.or(inherited) {
            return reuse_workspace_admission(
                self, actor, profile, envelope, machine, requested, binding,
            )
            .await;
        }
        let Some(requested) = requested else {
            ensure_unmanaged_paths(envelope)?;
            return Ok(WorkspaceAdmission {
                machine_id: machine.into(),
                binding: None,
                changes: vec![],
            });
        };
        let record = self.workspace(actor, &requested.id).await?;
        if record.revision != requested.revision {
            return Err(ServerError::Conflict);
        }
        let workspace = self
            .ensure_workspace_use(actor, &requested.id, profile)
            .await?;
        let (placement, mut changes) = workspace_placement(
            self,
            actor,
            &workspace,
            profile,
            envelope,
            (!machine.is_empty()).then_some(machine),
        )
        .await?;
        changes.extend(
            reserve_workspace_writer(self, &workspace.id, envelope.request.session_id).await?,
        );
        let mut binding = WorkspaceBinding {
            workspace_id: workspace.id.clone(),
            placement_id: placement.placement.id.clone(),
            generation: placement.placement.generation,
            actor_id: actor.actor_id,
            profile_id: profile.id,
            session_id: envelope.request.session_id,
            conversation_id: envelope.request.session_id,
            path: placement.placement.path.clone(),
            storage_id: placement.placement.storage_id.clone(),
            git: None,
            checkpoint_rules: matches!(
                &workspace.source,
                WorkspaceSource::Empty | WorkspaceSource::Git { .. }
            )
            .then(|| mochiba_checkpoint::CaptureRules {
                excludes: workspace.transfer.excludes.clone(),
                honor_gitignore: workspace.transfer.honor_gitignore,
                max_file_bytes: workspace.transfer.max_file_bytes,
                max_snapshot_bytes: workspace.transfer.max_snapshot_bytes,
            }),
            is_managed: matches!(
                workspace.source,
                WorkspaceSource::Empty | WorkspaceSource::Git { .. }
            ),
            is_create: !placement.is_ready,
        };
        changes.extend(
            configure_workspace_git(
                self,
                actor,
                &workspace,
                profile,
                record.revision,
                &mut binding,
                &placement,
            )
            .await?,
        );
        envelope.request.workspace.clone_from(&binding.path);
        changes.push(change(
            "session_workspaces",
            &envelope.request.session_id.to_string(),
            None,
            &binding,
        )?);
        Ok(WorkspaceAdmission {
            machine_id: placement.placement.machine_id,
            binding: Some(binding),
            changes,
        })
    }
    async fn ensure_workspace_use(
        &self,
        actor: &Principal,
        id: &str,
        profile: &Profile,
    ) -> Result<Workspace, ServerError> {
        let workspace = self.workspace(actor, id).await?.value;
        ensure_worktree_origin(self, actor, id, profile).await?;
        if !workspace.enabled
            || !is_workspace_user(self, actor, &workspace).await?
            || !workspace.allowed_profiles.contains(&profile.id)
            || !profile.enabled
            || !actor.is_profile_allowed(profile.id)
            || !actor.is_target_allowed(&profile.execution)
        {
            return Err(ServerError::Forbidden);
        }
        let target_allowed = match &workspace.source {
            WorkspaceSource::LocalDirectory { .. } => profile.execution.is_worker_identity(),
            WorkspaceSource::Empty | WorkspaceSource::Git { .. } => {
                profile.execution.is_staged_git_workspace_supported()
            }
        };
        if !target_allowed
            || matches!(&workspace.source, WorkspaceSource::Git { repository, .. } if gatehouse_wire::workspace_git_origin(repository, false).is_err())
        {
            return Err(ServerError::Unavailable);
        }
        Ok(workspace)
    }
}
async fn reuse_workspace_admission(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    envelope: &mut StartSessionEnvelope,
    machine: &str,
    requested: Option<&WorkspaceStart>,
    mut binding: WorkspaceBinding,
) -> Result<WorkspaceAdmission, ServerError> {
    let workspace = server
        .ensure_workspace_use(actor, &binding.workspace_id, profile)
        .await?;
    ensure_workspace_writer(server, &binding).await?;
    if requested.is_some_and(|spec| spec.id != workspace.id) {
        return Err(ServerError::Conflict);
    }
    let (_, placement): (_, super::placement::StoredPlacement) = server
        .document("workspace_placements", &workspace.id)
        .await?;
    if placement.placement.id != binding.placement_id
        || placement.placement.generation != binding.generation
        || placement.placement.path != binding.path
        || placement.placement.storage_id != binding.storage_id
    {
        return Err(ServerError::Conflict);
    }
    let (_, selected): (_, Machine) = server
        .document("machines", &placement.placement.machine_id)
        .await?;
    let network_caps = server
        .profile_required_network_capabilities(profile)
        .await?;
    ensure_placement_machine(&selected, profile, envelope, &network_caps)?;
    server
        .ensure_profile_network_machine(profile, &selected)
        .await?;
    ensure_placement_storage(&selected, placement.placement.storage_id.as_deref())?;
    crate::git::ensure_staged_workspace_machine(&workspace, profile, &selected)?;
    binding.is_create = !placement.is_ready;
    if (!machine.is_empty() && machine != placement.placement.machine_id)
        || (envelope.request.workspace != binding.path && requested.is_none())
        || binding.profile_id != profile.id
    {
        return Err(ServerError::Forbidden);
    }
    binding.session_id = envelope.request.session_id;
    binding.actor_id = actor.actor_id;
    let revision = server.workspace(actor, &workspace.id).await?.revision;
    let mut changes = configure_workspace_git(
        server,
        actor,
        &workspace,
        profile,
        revision,
        &mut binding,
        &placement,
    )
    .await?;
    envelope.request.workspace.clone_from(&binding.path);
    let prior = server
        .store
        .get(
            "session_workspaces",
            &envelope.request.session_id.to_string(),
        )
        .await?;
    let value = serde_json::to_value(&binding).map_err(|_| ServerError::Invalid)?;
    if prior.as_ref().is_none_or(|row| row.value != value) {
        changes.push(change(
            "session_workspaces",
            &envelope.request.session_id.to_string(),
            prior.map(|row| row.revision),
            &binding,
        )?);
    }
    Ok(WorkspaceAdmission {
        machine_id: placement.placement.machine_id,
        binding: Some(binding),
        changes,
    })
}
