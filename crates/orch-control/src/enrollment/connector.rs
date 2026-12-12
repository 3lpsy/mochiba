use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock, watch};

use super::run::{load_identity, now};
use super::store::IdentityStore;
use crate::{ClientMessage, ControlConnection, ControlConnector, ControlError, GrpcConnector};

pub struct IdentityConnector {
    directory: PathBuf,
    generation: AtomicU64,
    credentials: RwLock<()>,
    attachment_channel: Mutex<Option<(u64, tonic::transport::Channel)>>,
}

impl IdentityConnector {
    pub fn new(directory: impl Into<PathBuf>) -> Result<Self, ControlError> {
        let directory = directory.into();
        load_identity(&directory)?;
        Ok(Self {
            directory,
            generation: AtomicU64::new(0),
            credentials: RwLock::new(()),
            attachment_channel: Mutex::new(None),
        })
    }

    pub(crate) async fn redeem(
        &self,
        lease: &gatehouse_wire::CredentialLease,
    ) -> Result<orch_runtime::SecretString, ControlError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        GrpcConnector::new(identity.tls_config())?
            .redeem(lease)
            .await
    }

    pub(crate) async fn refresh_auth(
        &self,
        metadata: &gatehouse_wire::AuthRefreshMetadata,
        auth: &orch_runtime::SecretString,
    ) -> Result<u64, ControlError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        GrpcConnector::new(identity.tls_config())?
            .refresh_auth(metadata, auth)
            .await
    }

    pub(crate) async fn redeem_agent_tool_token(
        &self,
        grant_id: gatehouse_wire::RequestId,
    ) -> Result<(orch_runtime::SecretString, u64), ControlError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        GrpcConnector::new(identity.tls_config())?
            .redeem_agent_tool_token(grant_id)
            .await
    }

    pub(crate) async fn refresh_agent_tool_token(
        &self,
        session_id: gatehouse_wire::SessionId,
    ) -> Result<(orch_runtime::SecretString, u64), ControlError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        GrpcConnector::new(identity.tls_config())?
            .refresh_agent_tool_token(session_id)
            .await
    }

    pub(crate) async fn agent_tool_rpc(
        &self,
        token: &orch_runtime::SecretString,
        request: &gatehouse_wire::AgentToolRpcRequest,
    ) -> Result<gatehouse_wire::AgentToolRpcResponse, ControlError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        GrpcConnector::new(identity.tls_config())?
            .agent_tool_rpc(token, request)
            .await
    }

    pub(crate) async fn download_artifact(
        &self,
        artifact: &gatehouse_wire::WorkspaceGitArtifact,
        root: &Path,
        limits: &orch_workspace_git::Limits,
    ) -> Result<orch_workspace_git::Snapshot, orch_workspace_git::GitError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)
            .map_err(|_| orch_workspace_git::GitError::CredentialDenied)?;
        if identity.identity.binding.orchestrator_id.to_string() != artifact.orchestrator_id
            || identity.identity.binding.profile_id != artifact.profile_id
        {
            return Err(orch_workspace_git::GitError::CredentialDenied);
        }
        GrpcConnector::new(identity.tls_config())
            .map_err(|_| orch_workspace_git::GitError::CredentialDenied)?
            .download_artifact(artifact, root, limits)
            .await
    }

    pub(crate) async fn workspace_git_credentials(
        &self,
        binding: &gatehouse_wire::WorkspaceBinding,
    ) -> Result<orch_workspace_git::GitCredentials, orch_workspace_git::GitError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)
            .map_err(|_| orch_workspace_git::GitError::CredentialDenied)?;
        if identity.identity.binding.profile_id != binding.profile_id {
            return Err(orch_workspace_git::GitError::CredentialDenied);
        }
        GrpcConnector::new(identity.tls_config())
            .map_err(|_| orch_workspace_git::GitError::CredentialDenied)?
            .workspace_git_credentials(binding)
            .await
    }

    pub(crate) async fn download_remote_asset(
        &self,
        query: &gatehouse_wire::RemoteAssetBlobQuery,
    ) -> Result<Vec<u8>, ControlError> {
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        GrpcConnector::new(identity.tls_config())?
            .download_remote_asset(query)
            .await
    }

    pub(crate) async fn fetch_session_attachment_chunk(
        &self,
        session_id: gatehouse_wire::SessionId,
        attachment_id: gatehouse_wire::RequestId,
        offset: u64,
    ) -> Result<orch_core::SessionAttachmentChunk, ControlError> {
        let _guard = self.credentials.read().await;
        let current_gen = self.generation();
        let cached = {
            let slot = self.attachment_channel.lock().await;
            slot.as_ref()
                .filter(|(cached_gen, _)| *cached_gen == current_gen)
                .map(|(_, ch)| ch.clone())
        };
        if let Some(channel) = cached {
            match GrpcConnector::fetch_session_attachment_chunk_on_channel(
                channel,
                session_id,
                attachment_id,
                offset,
            )
            .await
            {
                Ok(chunk) => return Ok(chunk),
                Err(ControlError::Unavailable) => {
                    *self.attachment_channel.lock().await = None;
                }
                Err(error) => return Err(error),
            }
        }
        let identity = load_identity(&self.directory)?;
        let channel = GrpcConnector::new(identity.tls_config())?
            .connect_attachment_channel()
            .await?;
        *self.attachment_channel.lock().await = Some((current_gen, channel.clone()));
        GrpcConnector::fetch_session_attachment_chunk_on_channel(
            channel,
            session_id,
            attachment_id,
            offset,
        )
        .await
    }

    pub fn identity_directory(&self) -> &Path {
        &self.directory
    }

    pub async fn renew_once(&self) -> Result<(), ControlError> {
        let _guard = self.credentials.write().await;
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self.attachment_channel.lock().await = None;
        let mut store = IdentityStore::existing(&self.directory)?;
        let identity = store.installed(now()?)?;
        let connector = GrpcConnector::new(identity.tls_config())?;
        let response = connector
            .renew(&store.record.certificate_request_pem)
            .await?;
        if response.enrollment_id != identity.identity.binding.orchestrator_id.to_string() {
            return Err(ControlError::Unauthorized);
        }
        store.install(response, now()?)?;
        Ok(())
    }

    pub async fn renew_until_shutdown(
        &self,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ControlError> {
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            let identity = load_identity(&self.directory)?;
            let remaining = identity
                .identity
                .expires_at_unix_seconds
                .saturating_sub(now()?);
            let delay = Duration::from_secs(remaining.saturating_sub(300).max(1));
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                _ = shutdown.changed() => return Ok(()),
            }
            match self.renew_once().await {
                Ok(()) => {
                    tracing::info!("orchestrator identity renewed");
                }
                Err(ControlError::Unavailable) => {
                    tracing::warn!("identity renewal unavailable; retrying");
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_secs(5)) => {}
                        _ = shutdown.changed() => return Ok(()),
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "identity renewal failed");
                    return Err(error);
                }
            }
        }
    }
}

#[async_trait]
impl ControlConnector for IdentityConnector {
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    async fn connect(
        &self,
        hello: ClientMessage,
    ) -> Result<Box<dyn ControlConnection>, ControlError> {
        let _guard = self.credentials.read().await;
        let generation = self.generation();
        let identity = load_identity(&self.directory)?;
        let inner = tokio::time::timeout(
            Duration::from_secs(30),
            GrpcConnector::new(identity.tls_config())?.connect(hello),
        )
        .await
        .map_err(|_| ControlError::Unavailable)??;
        Ok(Box::new(IdentityConnection { inner, generation }))
    }
}

#[async_trait]
impl crate::grpc::EgressTunnelConnector for IdentityConnector {
    async fn open_egress_tunnel(&self) -> Result<crate::grpc::EgressTunnelStream, ControlError> {
        // Acquire read lock + fresh TLS config so EgressTunnel survives 24h mTLS cert renewal.
        let _guard = self.credentials.read().await;
        let identity = load_identity(&self.directory)?;
        tokio::time::timeout(
            Duration::from_secs(30),
            GrpcConnector::new(identity.tls_config())?.open_egress_tunnel(),
        )
        .await
        .map_err(|_| ControlError::Unavailable)?
    }
}

struct IdentityConnection {
    inner: Box<dyn ControlConnection>,
    generation: u64,
}

#[async_trait]
impl ControlConnection for IdentityConnection {
    fn generation(&self) -> u64 {
        self.generation
    }
    async fn send(&mut self, message: ClientMessage) -> Result<(), ControlError> {
        self.inner.send(message).await
    }
    async fn receive(&mut self) -> Result<Option<crate::ServerMessage>, ControlError> {
        self.inner.receive().await
    }
}
