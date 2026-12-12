use super::fork_workspace::child_workspace;
use crate::{
    ConversationCheckpointsLegacy as _, ConversationCheckpointsRecords as _,
    ConversationCheckpointsRestore as _, ConversationControlGuard as _, ConversationLifecycle as _,
    checkpoints::records::checkpoint_origin, records::session_target,
};
use gatehouse_conversation::{ForkCheckpoint, RestoreCheckpoint, RestoreScope, TurnCheckpoint};
use gatehouse_wire::{ActorId, EnsureValid, SessionAction, SessionId, StartSessionEnvelope};
use mochiba_providers::{ProviderBindings as _, ProviderLaunch as _};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError, SessionRecord,
    service::{digest, ensure_name},
};
use mochiba_workspaces::WorkspaceBindings as _;
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize)]
pub(super) struct ForkReceipt {
    owner: ActorId,
    pub(super) source: SessionId,
    pub(super) sequence: u64,
    pub(super) scope: RestoreScope,
    fingerprint: String,
}

pub trait ConversationCheckpointsFork {
    fn fork_checkpoint(
        &self,
        actor: &Principal,
        source: SessionId,
        sequence: u64,
        request: &ForkCheckpoint,
    ) -> impl Future<Output = Result<TurnCheckpoint, ServerError>> + Send;
    fn launch_child_session(
        &self,
        actor: &Principal,
        source: &SessionRecord,
        request: &ForkCheckpoint,
        workflow_name: Option<&str>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ConversationCheckpointsFork for Gatehouse {
    async fn fork_checkpoint(
        &self,
        actor: &Principal,
        source: SessionId,
        sequence: u64,
        request: &ForkCheckpoint,
    ) -> Result<TurnCheckpoint, ServerError> {
        request
            .destination
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        request
            .launch_id
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        ensure_name(&request.machine_id)?;
        if request.destination == source
            || sequence == 0
            || (request.workspace_id.is_some() && request.workspace_path.is_some())
        {
            return Err(ServerError::Invalid);
        }
        let record = self
            .checkpoint_access(actor, source, SessionAction::Start)
            .await?;
        self.checkpoint_access(actor, source, SessionAction::Observe)
            .await?;
        let checkpoint = self.checkpoint_at(actor, source, sequence).await?;
        if request.scope == RestoreScope::ConversationAndFiles {
            if !checkpoint.has_workspace_changeset || request.workspace_path.is_some() {
                return Err(ServerError::Invalid);
            }
            self.checkpoint_access(actor, source, SessionAction::BrowseFiles)
                .await?;
            self.ensure_session_workspace_access(actor, &record).await?;
        }
        let fingerprint = digest(
            &serde_json::to_vec(&(source, sequence, request)).map_err(|_| ServerError::Invalid)?,
        );
        {
            let _guard = self.mutation.lock().await;
            let id = request.destination.to_string();
            if let Some(row) = self.store.get("checkpoint_forks", &id).await? {
                let receipt: ForkReceipt =
                    serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
                if receipt.owner != actor.actor_id || receipt.fingerprint != fingerprint {
                    return Err(ServerError::Conflict);
                }
                if checkpoint_origin(self, request.destination)
                    .await?
                    .is_some()
                {
                    return Ok(checkpoint);
                }
            } else {
                if self.store.get("sessions", &id).await?.is_some() {
                    return Err(ServerError::Conflict);
                }
                self.save(
                    "checkpoint_forks",
                    &id,
                    None,
                    &ForkReceipt {
                        owner: actor.actor_id,
                        source,
                        sequence,
                        scope: request.scope,
                        fingerprint,
                    },
                )
                .await?;
            }
        }
        self.launch_child_session(actor, &record, request, None)
            .await?;
        self.await_session_ready(request.destination).await?;
        self.restore_checkpoint(
            actor,
            source,
            sequence,
            RestoreCheckpoint {
                destination: request.destination,
                scope: request.scope,
            },
        )
        .await
    }
    async fn launch_child_session(
        &self,
        actor: &Principal,
        source: &SessionRecord,
        request: &ForkCheckpoint,
        workflow_name: Option<&str>,
    ) -> Result<(), ServerError> {
        let (_, profile): (_, Profile) = self
            .document("profiles", &source.start.request.profile_id.to_string())
            .await?;
        let target = match &request.target {
            Some(target) => target.clone(),
            None => session_target(self, source).await?,
        };
        let mut start: StartSessionEnvelope = source.start.clone();
        start.idempotency_key = request.launch_id;
        start.request.session_id = request.destination;
        start.request.harness = target.harness;
        let opts = &mut start.request.options;
        opts.approval_policy = self.effective_session_policy(actor, source.id).await?;
        opts.allowed_approval_policies
            .retain(|value| profile.approval_policies.contains(value));
        if request.is_review {
            use gatehouse_wire::ApprovalPolicy::{OnRequest, Untrusted};
            if !matches!(opts.approval_policy, Untrusted | OnRequest) {
                opts.approval_policy = [Untrusted, OnRequest]
                    .into_iter()
                    .find(|p| opts.allowed_approval_policies.contains(p))
                    .ok_or(ServerError::Forbidden)?;
            }
            opts.allowed_approval_policies
                .retain(|p| matches!(p, Untrusted | OnRequest));
        }
        opts.additional_directories.clear();
        opts.model = target.model;
        opts.provider_id = None;
        opts.provider_endpoint = None;
        opts.provider_bedrock = None;
        start.request.assets = profile.assets.clone();
        start
            .request
            .allowed_actions
            .retain(|action| profile.allowed_actions.contains(action));
        if !start
            .request
            .allowed_actions
            .contains(&SessionAction::SendInput)
        {
            return Err(ServerError::Forbidden);
        }
        let workspace = if let Some(path) = &request.workspace_path {
            let selected = std::path::Path::new(path);
            let original = std::path::Path::new(&source.start.request.workspace);
            if request.machine_id == source.machine_id
                && (selected.starts_with(original) || original.starts_with(selected))
            {
                return Err(ServerError::Conflict);
            }
            start.request.workspace = path.clone();
            None
        } else {
            Some(child_workspace(self, actor, &profile, source, request, workflow_name).await?)
        };
        let (start, credentials, binding) = if let Some(account) = target.account_id {
            let (start, credentials, binding) =
                self.resolve_provider_start(actor, start, &account).await?;
            (start, credentials, Some(binding))
        } else {
            if !source.credential_requests.is_empty()
                && target.harness != source.start.request.harness
            {
                return Err(ServerError::Forbidden);
            }
            let mut credentials = source.credential_requests.clone();
            for item in &mut credentials {
                item.session_id = request.destination;
            }
            self.ensure_unbound_credentials(actor, &credentials).await?;
            (start, credentials, None)
        };
        self.start_configured(
            actor,
            &request.machine_id,
            start,
            credentials,
            binding,
            workspace,
        )
        .await
    }
}
