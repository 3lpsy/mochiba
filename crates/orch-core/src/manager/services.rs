use super::services_network::{
    ensure_network_assignment, prepare_network_proxy, write_readonly_trust_file,
};
use crate::CoreError;
use async_trait::async_trait;
use gatehouse_wire::{
    ActorId, AssetKind, CredentialPurpose, EnsureValid, ExecutionTarget, HarnessEvent,
    ServiceGrant, SessionId, SessionNetworkConfig, StartSessionEnvelope, TurnId,
};
use orch_mcp::AgentToolUpstream;
use orch_network::{
    CertificateAuthority, NetworkPromptHandle, ProxyBackend, ProxyLease, Resolver, ServiceGateway,
};
use orch_runtime::{ExecutionBackend, SecretString};
use orch_secrets::{CredentialBroker, SecretError, SessionCredentialScope};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

/// Deferred activator invoked only when a new session launches (skipped on idempotent replay).
#[async_trait]
pub trait AgentToolsActivator: Send + Sync {
    async fn activate(&self) -> Result<AgentToolsSessionService, CoreError>;
}

pub enum AgentToolsProvider {
    Ready(AgentToolsSessionService),
    Deferred(Arc<dyn AgentToolsActivator>),
}

impl From<AgentToolsSessionService> for AgentToolsProvider {
    fn from(service: AgentToolsSessionService) -> Self {
        Self::Ready(service)
    }
}

pub struct AgentToolsSessionService {
    pub upstream: Arc<dyn AgentToolUpstream>,
    pub direct_token: Option<SecretString>,
    pub direct_expires_at: Option<u64>,
    pub direct_endpoint: Option<Url>,
    pub direct_ca_file: Option<PathBuf>,
    pub bridge_executable: String,
}

#[derive(Default)]
pub struct SessionServices {
    pub workspace_credentials: Option<Arc<dyn orch_workspace_git::WorkspaceCredentialSource>>,
    pub workspace_artifacts: Option<Arc<dyn orch_workspace_git::WorkspaceArtifactSource>>,
    pub session_attachments: Option<Arc<dyn crate::SessionAttachmentSource>>,
    pub workspace: Option<gatehouse_wire::WorkspaceBinding>,
    pub workspace_from: Option<gatehouse_wire::SessionId>,
    pub credentials: Option<SessionCredentials>,
    pub remote_assets: Option<SessionRemoteAssets>,
    pub proxy: Option<SessionProxy>,
    pub network: Option<SessionNetwork>,
    pub agent_tools: Option<crate::manager::AgentToolsProvider>,
    pub external_mcp: Option<SessionExternalMcp>,
}

/// Governed external MCP servers attached to a session assignment (leases redeemed at launch).
pub struct SessionExternalMcp {
    pub broker: Option<Arc<dyn CredentialBroker>>,
    pub scope: SessionCredentialScope,
    pub descriptors: Vec<gatehouse_wire::ExternalMcpLaunchDescriptor>,
    pub bridge_executable: Option<String>,
}

pub struct SessionCredentials {
    pub broker: Arc<dyn CredentialBroker>,
    pub refresher: Option<Arc<dyn orch_secrets::AuthRefresher>>,
    pub secrets: orch_secrets::SessionSecrets,
}

/// Remote assets fetched over mTLS and materialized atomically before harness launch.
pub struct SessionRemoteAssets {
    pub source: Arc<dyn orch_assets::AssetSource>,
    pub broker: Option<Arc<dyn CredentialBroker>>,
    pub scope: SessionCredentialScope,
    pub assets: Vec<orch_assets::RemoteAsset>,
}

/// Fail-closed credential broker used when a session has public remote assets only.
pub(crate) struct DenyCredentialBroker;

impl CredentialBroker for DenyCredentialBroker {
    fn redeem(
        &self,
        _lease: &gatehouse_wire::CredentialLease,
        _scope: &SessionCredentialScope,
        _now: u64,
    ) -> Result<SecretString, SecretError> {
        Err(SecretError::Denied)
    }
}

/// Trusted control-plane provision, explicitly bound to one authorized session assignment.
pub struct SessionProxy {
    pub gateway: Arc<ServiceGateway>,
    pub controller: ActorId,
    pub grant: ServiceGrant,
    pub ca: Arc<CertificateAuthority>,
}

/// Optional credentialless egress runtime dependencies for Tier 1 and Tier 2 enforcement.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Default)]
pub struct SessionEgressRuntime {
    pub is_gatehouse_tunnel_enabled: bool,
    pub is_egress_injection_enabled: bool,
    pub is_git_ssh_proxy_enabled: bool,
    pub is_socks5_proxy_enabled: bool,
    pub tunnel_transport: Option<Arc<dyn mochiba_egress_engine::EgressTunnelTransport>>,
    pub credential_broker: Option<Arc<dyn CredentialBroker>>,
    pub credential_scope: Option<SessionCredentialScope>,
    pub telemetry_tx: Option<mpsc::Sender<mochiba_egress_engine::EgressTrafficBatchPayload>>,
}

/// Control-plane resolved policy enforcement bundle plus local orchestrator proxy parameters.
pub struct SessionNetwork {
    pub config: SessionNetworkConfig,
    pub bind_address: IpAddr,
    pub prompt_timeout: Duration,
    pub resolver: Arc<dyn Resolver>,
    pub upstream_ca_pems: Vec<Vec<u8>>,
    pub is_tls_interception_enabled: bool,
    pub is_service_tunnels_enabled: bool,
    pub dns_servers: Vec<IpAddr>,
    pub is_cluster_dns_allowed: bool,
    pub egress: Option<SessionEgressRuntime>,
}

pub(in crate::manager) struct PreparedNetwork {
    pub(in crate::manager) prompts: Arc<NetworkPromptHandle>,
    pub(in crate::manager) events: mpsc::Receiver<HarnessEvent>,
    pub(in crate::manager) service_gateway: Option<Arc<ServiceGateway>>,
    pub(in crate::manager) proxy_port: u16,
    pub(in crate::manager) extra_internal_ports: Vec<u16>,
    pub(in crate::manager) egress_policy:
        Option<Arc<tokio::sync::RwLock<mochiba_egress_engine::CompiledEgressPolicy>>>,
    pub(in crate::manager) egress_secrets: Option<Arc<super::egress_secrets::Tier1SecretResolver>>,
}

pub(super) struct PreparedBackend {
    pub(super) backend: Arc<dyn ExecutionBackend>,
    pub(super) auth_refresh: Option<crate::manager::AuthRefreshState>,
    pub(super) network: Option<PreparedNetwork>,
    pub(super) proxy_port: Option<u16>,
    pub(super) agent_tools: Option<crate::manager::AgentToolsSessionService>,
}

impl SessionServices {
    pub(super) fn ensure_assignment(
        &self,
        envelope: &StartSessionEnvelope,
        is_service_tunnels_enabled: bool,
    ) -> Result<(), CoreError> {
        if let Some(credentials) = &self.credentials {
            credentials.secrets.ensure_assignment(envelope)?;
        }
        if let Some(remote) = &self.remote_assets {
            ensure_remote_assets_assignment(remote, envelope)?;
        }
        if let Some(external_mcp) = &self.external_mcp {
            super::external_mcp_policy::ensure_external_mcp_assignment(external_mcp, envelope)?;
        }
        if self.proxy.is_some() && self.network.is_some() {
            return Err(CoreError::Unauthorized(
                "cannot combine fixed proxy and network policy",
            ));
        }
        if let Some(proxy) = &self.proxy {
            proxy.grant.ensure_valid()?;
            if proxy.grant.owner_id != envelope.request.owner_id
                || proxy.grant.session_id != envelope.request.session_id
                || proxy.grant.protocol == gatehouse_wire::ServiceProtocol::Tcp
                || !matches!(envelope.request.execution, ExecutionTarget::Local { .. })
            {
                return Err(CoreError::Unauthorized(
                    "proxy grant does not match the local session",
                ));
            }
        }
        ensure_network_assignment(envelope, self.network.as_ref(), is_service_tunnels_enabled)
    }

    pub(super) async fn prepare(
        self,
        session_id: SessionId,
        mut backend: Arc<dyn ExecutionBackend>,
        home: &Path,
        latest_turn: Arc<std::sync::Mutex<Option<TurnId>>>,
        is_service_tunnels_enabled: bool,
    ) -> Result<PreparedBackend, CoreError> {
        let mut proxy_port = None;
        let agent_tools = match self.agent_tools {
            Some(crate::manager::AgentToolsProvider::Ready(service)) => Some(service),
            Some(crate::manager::AgentToolsProvider::Deferred(activator)) => {
                Some(activator.activate().await?)
            }
            None => None,
        };
        let extra_allowed_tcp = match agent_tools
            .as_ref()
            .and_then(|service| service.direct_endpoint.as_ref())
        {
            Some(endpoint) => {
                crate::manager::mcp_bridge::resolve_direct_endpoint_addrs(endpoint).await
            }
            None => Vec::new(),
        };
        if let Some(proxy) = self.proxy {
            let trust_file = write_readonly_trust_file(home, &proxy.ca)?;
            proxy
                .gateway
                .install(proxy.controller, proxy.grant.clone())
                .await?;
            let lease =
                ProxyLease::bind(proxy.gateway, proxy.controller, &proxy.grant.id, &proxy.ca)
                    .await?;
            proxy_port = Some(lease.address().port());
            backend = Arc::new(
                ProxyBackend::new(backend, lease, home, &trust_file, &proxy.ca)
                    .map_err(orch_driver::DriverError::from)?,
            );
        }
        let mut prepared_network = None;
        if let Some(network) = self.network {
            let (wrapped, prepared) = prepare_network_proxy(
                session_id,
                network,
                backend,
                home,
                latest_turn,
                is_service_tunnels_enabled,
                extra_allowed_tcp,
            )
            .await?;
            proxy_port = Some(prepared.proxy_port);
            backend = wrapped;
            prepared_network = Some(prepared);
        } else if is_service_tunnels_enabled && backend.kind() == orch_runtime::BackendKind::Local {
            backend = Arc::new(super::tunnel::ServiceTunnelsBackend::new(backend));
        }
        let mut auth_refresh = None;
        if let Some(credentials) = self.credentials {
            let staged = Arc::new(std::sync::Mutex::new(None));
            backend = Arc::new(orch_secrets::CredentialBackend::new_with_auth_tracker(
                backend,
                credentials.broker,
                credentials.secrets,
                Arc::clone(&staged),
            ));
            auth_refresh = Some(crate::manager::AuthRefreshState {
                staged,
                refresher: credentials.refresher,
            });
        }
        Ok(PreparedBackend {
            backend,
            auth_refresh,
            network: prepared_network,
            proxy_port,
            agent_tools,
        })
    }
}

fn ensure_remote_assets_assignment(
    remote: &SessionRemoteAssets,
    envelope: &StartSessionEnvelope,
) -> Result<(), CoreError> {
    if remote.scope.actor_id != envelope.actor_id
        || remote.scope.session_id != envelope.request.session_id
        || remote.scope.profile_id != envelope.request.profile_id
        || remote.scope.harness != envelope.request.harness
    {
        return Err(CoreError::Unauthorized(
            "remote asset scope does not match the session",
        ));
    }
    if remote.assets.len() > 512 {
        return Err(CoreError::Unauthorized("remote asset limit exceeded"));
    }
    for asset in &remote.assets {
        if asset.kind == AssetKind::Plugin && !asset.is_approved {
            return Err(CoreError::Unauthorized(
                "executable plugin assets require explicit approval",
            ));
        }
        if let Some(lease) = &asset.credential {
            lease.ensure_valid()?;
            if lease.actor_id != envelope.actor_id
                || lease.session_id != envelope.request.session_id
                || lease.orchestrator_id != remote.scope.orchestrator_id
                || lease.profile_id != envelope.request.profile_id
                || lease.harness != envelope.request.harness
                || lease.purpose != CredentialPurpose::AssetFetch
                || lease.environment_name != "ASSET_AUTH"
                || lease.recipient != asset.source_id
            {
                return Err(CoreError::Unauthorized(
                    "remote asset credential lease does not match session scope",
                ));
            }
        }
    }
    Ok(())
}

pub(super) struct PreparedServices {
    pub services: SessionServices,
    pub workspace: Option<gatehouse_wire::WorkspacePrepared>,
    pub staged_workspace: Option<orch_runtime::StagedWorkspaceInput>,
}
