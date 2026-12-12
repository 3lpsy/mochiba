use crate::{WorkspaceAdmissionService as _, WorkspaceBindings as _, WorkspaceService as _};
use gatehouse_wire::{EnsureValid, WORKSPACE_ARTIFACT_CHUNK_BYTES, WorkspaceGitArtifact};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{Gatehouse, Machine, Profile, ServerError, SessionRecord};
use std::future::Future;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub trait WorkspaceArtifactsDownload {
    fn workspace_artifact_chunk(
        &self,
        authenticated_machine: &str,
        descriptor: &WorkspaceGitArtifact,
        offset: u64,
    ) -> impl Future<Output = Result<Vec<u8>, ServerError>> + Send;
}

impl WorkspaceArtifactsDownload for Gatehouse {
    async fn workspace_artifact_chunk(
        &self,
        authenticated_machine: &str,
        descriptor: &WorkspaceGitArtifact,
        offset: u64,
    ) -> Result<Vec<u8>, ServerError> {
        descriptor
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        if authenticated_machine != descriptor.orchestrator_id
            || offset >= descriptor.manifest.bundle_bytes
            || !offset.is_multiple_of(WORKSPACE_ARTIFACT_CHUNK_BYTES as u64)
            || mochiba_state::service::now() >= descriptor.expires_at_unix_seconds
        {
            return Err(ServerError::Forbidden);
        }
        let _guard = self.mutation.lock().await;
        if self.connections.lock().await.get(authenticated_machine)
            != Some(&descriptor.connection_id)
        {
            return Err(ServerError::Forbidden);
        }
        let (_, machine): (_, Machine) = self.document("machines", authenticated_machine).await?;
        self.ensure_connection(&machine, descriptor.connection_id)
            .await?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &descriptor.profile_id.to_string())
            .await?;
        let (_, session): (_, SessionRecord) = self
            .document("sessions", &descriptor.session_id.to_string())
            .await?;
        if session.machine_id != authenticated_machine
            || session.owner_id != descriptor.actor_id
            || machine.profile_id != descriptor.profile_id
            || !matches!(session.status.as_str(), "pending" | "preparing")
        {
            return Err(ServerError::Forbidden);
        }
        let actor = artifact_actor(self, descriptor.actor_id).await?;
        self.ensure_workspace_use(&actor, &descriptor.workspace_id, &profile)
            .await?;
        self.ensure_session_workspace_runtime_access(&actor, &session)
            .await?;
        let current = self.workspace(&actor, &descriptor.workspace_id).await?;
        if current.revision != descriptor.workspace_revision {
            return Err(ServerError::Conflict);
        }
        let binding = self
            .workspace_session_binding(descriptor.session_id)
            .await?
            .ok_or(ServerError::Forbidden)?;
        if binding.git.as_ref().and_then(|g| g.artifact.as_ref()) != Some(descriptor)
            || binding.placement_id != descriptor.placement_id
            || binding.generation != descriptor.generation
            || binding.conversation_id != descriptor.conversation_id
            || binding.actor_id != descriptor.actor_id
            || binding.profile_id != descriptor.profile_id
        {
            return Err(ServerError::Forbidden);
        }
        let cache = self
            .workspace_artifacts
            .as_ref()
            .ok_or(ServerError::Unavailable)?;
        let snapshot = {
            let mut entries = cache.entries.lock().await;
            let entry = entries
                .get_mut(&descriptor.session_id)
                .ok_or(ServerError::Unavailable)?;
            if entry.descriptor.as_ref() != Some(descriptor)
                || entry.expires <= mochiba_state::service::now()
            {
                return Err(ServerError::Forbidden);
            }
            let length = (descriptor.manifest.bundle_bytes - offset)
                .min(WORKSPACE_ARTIFACT_CHUNK_BYTES as u64);
            entry.served_bytes = entry
                .served_bytes
                .checked_add(length)
                .ok_or(ServerError::Unavailable)?;
            if entry.served_bytes > descriptor.manifest.bundle_bytes * 2 {
                return Err(ServerError::Forbidden);
            }
            entry.snapshot.clone()
        };
        let mut file = tokio::fs::File::open(snapshot.bundle_path())
            .await
            .map_err(|_| ServerError::Unavailable)?;
        file.seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(|_| ServerError::Unavailable)?;
        let length = usize::try_from(
            (descriptor.manifest.bundle_bytes - offset).min(WORKSPACE_ARTIFACT_CHUNK_BYTES as u64),
        )
        .map_err(|_| ServerError::Invalid)?;
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes)
            .await
            .map_err(|_| ServerError::Unavailable)?;
        Ok(bytes)
    }
}
pub(crate) async fn artifact_actor(
    server: &Gatehouse,
    id: gatehouse_wire::ActorId,
) -> Result<mochiba_state::Principal, ServerError> {
    let row = server
        .store
        .get("users", &id.to_string())
        .await?
        .ok_or(ServerError::Forbidden)?;
    if row.value["enabled"] != true {
        return Err(ServerError::Forbidden);
    }
    let actor: mochiba_state::Principal = serde_json::from_value(row.value["principal"].clone())
        .map_err(|_| ServerError::Unavailable)?;
    if actor.actor_id != id {
        return Err(ServerError::Forbidden);
    }
    Ok(actor)
}
