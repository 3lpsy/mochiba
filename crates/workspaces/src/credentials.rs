use crate::{
    WorkspaceAdmissionService as _, WorkspaceBindings as _, artifacts::download::artifact_actor,
};
use gatehouse_wire::{EnsureValid, RequestId, WorkspaceBinding};
use gatehouse_workspace::{AcquisitionRoute, WorkspaceSource};
use mochiba_guards::MachineAccess as _;
use mochiba_networking::NetworkValidation as _;
use mochiba_state::{Gatehouse, Machine, Profile, ServerError, SessionRecord};
use std::future::Future;

pub trait WorkspaceCredentials {
    fn redeem_workspace_git(
        &self,
        machine_id: &str,
        connection: RequestId,
        binding: &WorkspaceBinding,
    ) -> impl Future<Output = Result<orch_runtime::SecretString, ServerError>> + Send;
}

impl WorkspaceCredentials for Gatehouse {
    async fn redeem_workspace_git(
        &self,
        machine_id: &str,
        connection: RequestId,
        binding: &WorkspaceBinding,
    ) -> Result<orch_runtime::SecretString, ServerError> {
        binding.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let source = binding.git.as_ref().ok_or(ServerError::Forbidden)?;
        let grant = source.credential.as_ref().ok_or(ServerError::Forbidden)?;
        if grant.connection_id != connection
            || grant.expires_at_unix_seconds <= mochiba_state::service::now()
            || self.connections.lock().await.get(machine_id) != Some(&connection)
            || self
                .workspace_session_binding(binding.session_id)
                .await?
                .as_ref()
                != Some(binding)
        {
            return Err(ServerError::Forbidden);
        }
        let (_, machine): (_, Machine) = self.document("machines", machine_id).await?;
        self.ensure_connection(&machine, connection).await?;
        let (_, session): (_, SessionRecord) = self
            .document("sessions", &binding.session_id.to_string())
            .await?;
        if session.machine_id != machine_id
            || session.owner_id != binding.actor_id
            || session.start.request.profile_id != binding.profile_id
            || machine.profile_id != binding.profile_id
            || !matches!(session.status.as_str(), "pending" | "preparing")
        {
            return Err(ServerError::Forbidden);
        }
        let (_, placement): (_, super::placement::StoredPlacement) = self
            .document("workspace_placements", &binding.workspace_id)
            .await?;
        if placement.is_ready
            || placement.placement.id != binding.placement_id
            || placement.placement.generation != binding.generation
            || placement.placement.path != binding.path
            || placement.placement.machine_id != machine_id
        {
            return Err(ServerError::Forbidden);
        }
        let actor = artifact_actor(self, binding.actor_id).await?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &binding.profile_id.to_string())
            .await?;
        if !profile.harnesses.contains(&session.start.request.harness)
            || !session
                .start
                .request
                .allowed_actions
                .is_subset(&profile.allowed_actions)
        {
            return Err(ServerError::Forbidden);
        }
        self.resolve_profile_network_for_machine(&profile, &machine)
            .await?;
        let workspace = self
            .ensure_workspace_use(&actor, &binding.workspace_id, &profile)
            .await?;
        self.ensure_session_workspace_runtime_access(&actor, &session)
            .await?;
        super::git::ensure_git_machine(&workspace, &profile, &machine)?;
        match &workspace.source {
            WorkspaceSource::Git {
                repository,
                reference,
                credential_id: Some(id),
                acquisition: AcquisitionRoute::Orchestrator,
                ssh_known_hosts,
                ca_pem,
            } if *id == grant.credential_id
                && *repository == source.repository
                && *reference == source.reference
                && *ssh_known_hosts == source.ssh_known_hosts
                && *ca_pem == source.ca_pem => {}
            _ => return Err(ServerError::Forbidden),
        }
        self.vault()?
            .resolve_git(
                gatehouse_vault::Access {
                    actor_id: actor.actor_id,
                    is_admin: actor.is_admin,
                },
                &grant.credential_id,
                &source.repository,
                binding.profile_id,
            )
            .await
            .map_err(Into::into)
    }
}
