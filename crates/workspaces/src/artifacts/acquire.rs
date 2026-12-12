use super::{credentials::Credentials, request::build_acquisition_request};
use crate::{WorkspaceAdmissionService as _, WorkspaceService as _};
use gatehouse_wire::{
    EnsureValid, StartSessionEnvelope, WorkspaceBinding, WorkspaceGitArtifact, WorkspaceGitManifest,
};
use gatehouse_workspace::{AcquisitionRoute, Workspace, WorkspaceSource};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, workspace_artifacts::Entry,
};
use orch_workspace_git::{AcquisitionRequest, PinnedOrigin};
use std::{future::Future, sync::Arc};

pub trait WorkspaceArtifactsAcquire {
    fn prepare_gatehouse_git(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
        envelope: &StartSessionEnvelope,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
}

impl WorkspaceArtifactsAcquire for Gatehouse {
    async fn prepare_gatehouse_git(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
        envelope: &StartSessionEnvelope,
    ) -> Result<bool, ServerError> {
        envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let record = self.workspace(actor, id).await?;
        if record.revision != revision {
            return Err(ServerError::Conflict);
        }
        let WorkspaceSource::Git {
            repository,
            reference,
            credential_id,
            acquisition: AcquisitionRoute::Gatehouse,
            ssh_known_hosts,
            ca_pem,
        } = &record.value.source
        else {
            return Ok(false);
        };
        let (_, profile): (_, Profile) = self
            .document("profiles", &envelope.request.profile_id.to_string())
            .await?;
        if actor.actor_id != envelope.actor_id
            || actor.actor_id != envelope.request.owner_id
            || !profile.harnesses.contains(&envelope.request.harness)
            || !profile
                .allowed_actions
                .contains(&gatehouse_wire::SessionAction::Start)
        {
            return Err(ServerError::Forbidden);
        }
        self.ensure_workspace_use(actor, id, &profile).await?;
        if self
            .store
            .get("workspace_placements", id)
            .await?
            .is_some_and(|p| p.value["is_ready"] == true)
        {
            return Ok(false);
        }
        let cache = self
            .workspace_artifacts
            .as_ref()
            .ok_or(ServerError::Unavailable)?;
        let session = envelope.request.session_id;
        if let Some(entry) = cache.entries.lock().await.get(&session) {
            return if entry.actor == actor.actor_id
                && entry.profile == profile.id
                && entry.workspace == id
                && entry.revision == revision
                && entry.expires > mochiba_state::service::now()
            {
                Ok(false)
            } else {
                Err(ServerError::Conflict)
            };
        }
        let (request, extra_origin, push_username) = build_acquisition_request(
            self,
            cache,
            actor,
            profile.id,
            id,
            repository,
            reference,
            ssh_known_hosts.as_deref(),
            ca_pem.as_deref(),
        )
        .await?;
        acquire_and_cache_snapshot(
            self,
            cache,
            actor,
            &profile,
            id,
            revision,
            session,
            &request,
            credential_id.as_deref(),
            push_username.as_deref(),
            extra_origin,
        )
        .await?;
        Ok(true)
    }
}

#[allow(clippy::too_many_arguments)]
async fn acquire_and_cache_snapshot(
    server: &Gatehouse,
    cache: &Arc<mochiba_state::workspace_artifacts::Artifacts>,
    actor: &Principal,
    profile: &Profile,
    id: &str,
    revision: u64,
    session: gatehouse_wire::SessionId,
    request: &AcquisitionRequest,
    credential_id: Option<&str>,
    push_username: Option<&str>,
    extra_origin: Option<PinnedOrigin>,
) -> Result<(), ServerError> {
    let _slot = cache
        .acquisition_slots
        .try_acquire()
        .map_err(|_| ServerError::Unavailable)?;
    let snapshot = cache
        .acquirer
        .acquire_with_origin(
            request,
            &Credentials {
                server,
                actor,
                profile: profile.id,
                id: credential_id,
                push_username,
            },
            extra_origin,
        )
        .await
        .map_err(|error| {
            tracing::warn!(target: "gatehouse_server::workspace_artifacts::acquire", %error, reason = "workspace_git_acquisition_failed", "Git workspace acquisition failed");
            ServerError::Unavailable
        })?;
    let current = server.workspace(actor, id).await?;
    if current.revision != revision {
        return Err(ServerError::Conflict);
    }
    server.ensure_workspace_use(actor, id, profile).await?;
    cache
        .insert(
            session,
            Entry {
                actor: actor.actor_id,
                profile: profile.id,
                workspace: id.into(),
                revision,
                snapshot: Arc::new(snapshot),
                expires: mochiba_state::service::now() + 300,
                descriptor: None,
                served_bytes: 0,
            },
        )
        .await
}

pub(crate) async fn bind_git_artifact(
    server_state: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    revision: u64,
    binding: &WorkspaceBinding,
    machine_id: &str,
) -> Result<WorkspaceGitArtifact, ServerError> {
    let cache = server_state
        .workspace_artifacts
        .as_ref()
        .ok_or(ServerError::Unavailable)?;
    let (_, machine): (_, Machine) = server_state.document("machines", machine_id).await?;
    let connection_id = machine.connection_id.ok_or(ServerError::Unavailable)?;
    server_state
        .ensure_connection(&machine, connection_id)
        .await?;
    let mut entries = cache.entries.lock().await;
    let entry = entries
        .get_mut(&binding.session_id)
        .ok_or(ServerError::Unavailable)?;
    if entry.expires <= mochiba_state::service::now()
        || entry.actor != actor.actor_id
        || entry.profile != binding.profile_id
        || entry.workspace != workspace.id
        || entry.revision != revision
        || binding.actor_id != actor.actor_id
        || machine.profile_id != binding.profile_id
    {
        return Err(ServerError::Forbidden);
    }
    let m = entry.snapshot.manifest();
    let descriptor = WorkspaceGitArtifact {
        artifact_id: entry
            .descriptor
            .as_ref()
            .map_or_else(gatehouse_wire::RequestId::new, |d| d.artifact_id),
        manifest: WorkspaceGitManifest {
            repository: m.repository.clone(),
            commit: m.commit.clone(),
            sha256: m.sha256.clone(),
            bundle_bytes: m.bundle_bytes,
            file_count: m.file_count,
            checkout_bytes: m.checkout_bytes,
        },
        workspace_id: workspace.id.clone(),
        workspace_revision: revision,
        profile_id: binding.profile_id,
        actor_id: actor.actor_id,
        session_id: binding.session_id,
        conversation_id: binding.conversation_id,
        placement_id: binding.placement_id.clone(),
        generation: binding.generation,
        orchestrator_id: machine_id.into(),
        connection_id,
        expires_at_unix_seconds: entry.expires,
    };
    descriptor
        .ensure_valid()
        .map_err(|_| ServerError::Invalid)?;
    if entry
        .descriptor
        .as_ref()
        .is_some_and(|prior| prior != &descriptor)
    {
        return Err(ServerError::Conflict);
    }
    entry.descriptor = Some(descriptor.clone());
    Ok(descriptor)
}
