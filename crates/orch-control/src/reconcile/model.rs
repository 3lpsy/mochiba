use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use orch_core::SessionManager;

use crate::{ControlConnector, ControlError, Heartbeat};

/// Local orchestrator network policy proxy settings attached to a `ControlLoop`.
#[derive(Clone)]
pub struct ControlNetworkConfig {
    pub bind_address: IpAddr,
    pub prompt_timeout: Duration,
    pub is_tls_interception_enabled: bool,
    pub is_service_tunnels_enabled: bool,
    pub upstream_ca_pems: Vec<Vec<u8>>,
    pub resolver: Arc<dyn orch_network::Resolver>,
    pub dns_servers: Vec<IpAddr>,
    pub is_cluster_dns_allowed: bool,
}

pub struct ControlLoopConfig {
    pub heartbeat: Heartbeat,
    pub heartbeat_interval: Duration,
    pub reconnect_delay: Duration,
    pub max_pending_events: usize,
    pub max_pending_bytes: usize,
}

impl ControlLoopConfig {
    pub fn ensure_valid(&self) -> Result<(), ControlError> {
        self.heartbeat.ensure_valid()?;
        if self.heartbeat_interval < Duration::from_millis(100)
            || self.heartbeat_interval > Duration::from_mins(5)
            || self.reconnect_delay < Duration::from_millis(10)
            || self.reconnect_delay > Duration::from_mins(1)
            || self.max_pending_events == 0
            || self.max_pending_events > 10_000
            || self.max_pending_bytes < 1024
            || self.max_pending_bytes > 128 * 1024 * 1024
        {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
}

pub struct ControlLoop {
    pub(super) run_lock: tokio::sync::Mutex<()>,
    pub(super) spool: Option<Arc<crate::spool::Spool>>,
    pub(super) workspace_credentials:
        Option<Arc<dyn orch_workspace_git::WorkspaceCredentialSource>>,
    pub(super) workspace_artifacts: Option<Arc<dyn orch_workspace_git::WorkspaceArtifactSource>>,
    pub(super) asset_source: Option<Arc<dyn crate::AssetSourceFactory>>,
    pub(super) session_attachments: Option<Arc<dyn orch_core::SessionAttachmentSource>>,
    pub(super) credential_broker: Option<Arc<dyn orch_secrets::CredentialBroker>>,
    pub(super) auth_refresher: Option<Arc<dyn orch_secrets::AuthRefresher>>,
    pub(super) network: Option<ControlNetworkConfig>,
    pub(super) egress_tunnel_connector: Option<Arc<dyn crate::grpc::EgressTunnelConnector>>,
    pub(super) agent_tool_broker: Option<Arc<dyn crate::AgentToolBroker>>,
    pub(super) agent_tools_config: crate::AgentToolsControlConfig,
    pub(super) connector: Arc<dyn ControlConnector>,
    pub(super) manager: Arc<SessionManager>,
    pub(super) config: ControlLoopConfig,
}

impl ControlLoop {
    pub fn with_spool(
        mut self,
        path: impl AsRef<std::path::Path>,
        identity: crate::SpoolIdentity,
    ) -> Result<Self, ControlError> {
        if identity.orchestrator_id != self.config.heartbeat.orchestrator_id {
            return Err(ControlError::Unauthorized);
        }
        let spool = crate::spool::Spool::open(
            path.as_ref(),
            identity,
            self.config.max_pending_events,
            self.config.max_pending_bytes,
        )?;
        spool.load()?;
        self.spool = Some(Arc::new(spool));
        Ok(self)
    }

    #[must_use]
    pub fn with_credential_broker(
        mut self,
        broker: Arc<dyn orch_secrets::CredentialBroker>,
    ) -> Self {
        self.credential_broker = Some(broker);
        self
    }

    #[must_use]
    pub fn with_auth_refresher(mut self, refresher: Arc<dyn orch_secrets::AuthRefresher>) -> Self {
        self.auth_refresher = Some(refresher);
        self
    }

    #[must_use]
    pub fn with_workspace_artifacts(
        mut self,
        source: Arc<dyn orch_workspace_git::WorkspaceArtifactSource>,
    ) -> Self {
        self.workspace_artifacts = Some(source);
        self
    }

    #[must_use]
    pub fn with_workspace_credentials(
        mut self,
        source: Arc<dyn orch_workspace_git::WorkspaceCredentialSource>,
    ) -> Self {
        self.workspace_credentials = Some(source);
        self
    }

    #[must_use]
    pub fn with_asset_source(mut self, source: Arc<dyn crate::AssetSourceFactory>) -> Self {
        self.asset_source = Some(source);
        self
    }

    #[must_use]
    pub fn with_network_config(mut self, network: ControlNetworkConfig) -> Self {
        self.network = Some(network);
        self
    }

    /// Wires renewable mTLS `IdentityConnector` for Tier 2 `OrchestratorGateway/EgressTunnel`.
    #[must_use]
    pub fn with_identity_egress_tunnel(mut self, connector: Arc<crate::IdentityConnector>) -> Self {
        self.egress_tunnel_connector = Some(connector);
        self
    }

    /// Wires static-cert `GrpcConnector` for Tier 2 `OrchestratorGateway/EgressTunnel`.
    #[must_use]
    pub fn with_grpc_egress_tunnel(mut self, connector: Arc<crate::GrpcConnector>) -> Self {
        self.egress_tunnel_connector = Some(connector);
        self
    }

    #[must_use]
    pub fn with_agent_tool_broker(mut self, broker: Arc<dyn crate::AgentToolBroker>) -> Self {
        self.agent_tool_broker = Some(broker);
        self
    }

    #[must_use]
    pub fn with_agent_tools_config(mut self, config: crate::AgentToolsControlConfig) -> Self {
        self.agent_tools_config = config;
        self
    }

    #[must_use]
    pub fn with_session_attachments(
        mut self,
        source: Arc<dyn orch_core::SessionAttachmentSource>,
    ) -> Self {
        self.session_attachments = Some(source);
        self
    }

    pub fn new(
        connector: Arc<dyn ControlConnector>,
        manager: Arc<SessionManager>,
        config: ControlLoopConfig,
    ) -> Result<Self, ControlError> {
        config.ensure_valid()?;
        Ok(Self {
            run_lock: tokio::sync::Mutex::new(()),
            spool: None,
            credential_broker: None,
            auth_refresher: None,
            network: None,
            egress_tunnel_connector: None,
            agent_tool_broker: None,
            agent_tools_config: crate::AgentToolsControlConfig::default(),
            workspace_artifacts: None,
            workspace_credentials: None,
            asset_source: None,
            session_attachments: None,
            connector,
            manager,
            config,
        })
    }
}
