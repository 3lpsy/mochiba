use crate::SessionAdmission as _;
use gatehouse_workspace::Workspace;
use mochiba_providers::{ProviderBindings as _, ProviderLaunch as _};
use mochiba_state::{Gatehouse, Principal, ServerError, Versioned};
use mochiba_workspaces::{
    StartWorkspaceRequest, WorkspaceArtifactsAcquire as _, WorkspaceArtifactsCache as _,
    WorkspaceBindings as _, WorkspaceService as _, WorkspaceStart,
};
use std::future::Future;

pub trait SessionWorkspace {
    fn session_workspace(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Option<Versioned<Workspace>>, ServerError>> + Send;
    fn start_workspace(
        &self,
        actor: &Principal,
        id: &str,
        request: StartWorkspaceRequest,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl SessionWorkspace for Gatehouse {
    async fn session_workspace(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Option<Versioned<Workspace>>, ServerError> {
        let session = self.session(actor, id).await?.value;
        match self.workspace_session_binding(session.id).await? {
            Some(binding) => Ok(Some(self.workspace(actor, &binding.workspace_id).await?)),
            None => Ok(None),
        }
    }
    async fn start_workspace(
        &self,
        actor: &Principal,
        id: &str,
        request: StartWorkspaceRequest,
    ) -> Result<(), ServerError> {
        mochiba_state::service::ensure_name(id)?;
        if request.account_id.is_some() && !request.credentials.is_empty() {
            return Err(ServerError::Invalid);
        }
        let spec = WorkspaceStart {
            id: id.into(),
            revision: request.expected_revision,
        };
        let (envelope, credentials, provider) = if let Some(account) = request.account_id {
            let (envelope, credentials, provider) = self
                .resolve_provider_start(actor, request.envelope, &account)
                .await?;
            (envelope, credentials, Some(provider))
        } else {
            if request.envelope.request.options.provider_endpoint.is_some()
                || request.envelope.request.options.provider_bedrock.is_some()
                || request.envelope.request.options.provider_id.is_some()
            {
                return Err(ServerError::Forbidden);
            }
            self.ensure_unbound_credentials(actor, &request.credentials)
                .await?;
            (request.envelope, request.credentials, None)
        };
        let session = envelope.request.session_id;
        let is_prepared = self
            .prepare_gatehouse_git(actor, id, request.expected_revision, &envelope)
            .await?;
        let result = self
            .start_configured(actor, "", envelope, credentials, provider, Some(spec))
            .await;
        if result.is_err() && is_prepared {
            self.release_workspace_artifact(session, None).await;
        }
        result
    }
}
