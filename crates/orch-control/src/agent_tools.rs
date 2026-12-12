use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use gatehouse_wire::{
    AgentToolKind, AgentToolRpcRequest, AgentToolRpcResponse, RequestId, SessionId,
};
use orch_mcp::{AgentToolUpstream, McpError};
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::sync::RwLock;
use url::Url;

use crate::{ControlError, GrpcConnector, IdentityConnector};

#[derive(Debug, Default, Clone)]
pub struct AgentToolsControlConfig {
    pub endpoint: Option<Url>,
    pub ca_file: Option<PathBuf>,
    pub bridge_executable: Option<PathBuf>,
}

#[async_trait]
pub trait AgentToolBroker: Send + Sync {
    async fn redeem(&self, grant_id: RequestId) -> Result<(SecretString, u64), ControlError>;
    async fn refresh(&self, session_id: SessionId) -> Result<(SecretString, u64), ControlError>;
    async fn rpc(
        &self,
        token: &SecretString,
        request: &AgentToolRpcRequest,
    ) -> Result<AgentToolRpcResponse, ControlError>;
}

pub struct RemoteAgentToolBroker {
    connector: Arc<IdentityConnector>,
}

impl RemoteAgentToolBroker {
    pub fn new(connector: Arc<IdentityConnector>) -> Self {
        Self { connector }
    }
}

#[async_trait]
impl AgentToolBroker for RemoteAgentToolBroker {
    async fn redeem(&self, grant_id: RequestId) -> Result<(SecretString, u64), ControlError> {
        self.connector.redeem_agent_tool_token(grant_id).await
    }

    async fn refresh(&self, session_id: SessionId) -> Result<(SecretString, u64), ControlError> {
        self.connector.refresh_agent_tool_token(session_id).await
    }

    async fn rpc(
        &self,
        token: &SecretString,
        request: &AgentToolRpcRequest,
    ) -> Result<AgentToolRpcResponse, ControlError> {
        self.connector.agent_tool_rpc(token, request).await
    }
}

#[async_trait]
impl AgentToolBroker for GrpcConnector {
    async fn redeem(&self, grant_id: RequestId) -> Result<(SecretString, u64), ControlError> {
        self.redeem_agent_tool_token(grant_id).await
    }

    async fn refresh(&self, session_id: SessionId) -> Result<(SecretString, u64), ControlError> {
        self.refresh_agent_tool_token(session_id).await
    }

    async fn rpc(
        &self,
        token: &SecretString,
        request: &AgentToolRpcRequest,
    ) -> Result<AgentToolRpcResponse, ControlError> {
        self.agent_tool_rpc(token, request).await
    }
}

struct SessionTokenState {
    token: SecretString,
    issued_at: u64,
    expires_at: u64,
}

/// Orchestrator-side MCP upstream calling `OrchestratorGateway::AgentToolRpc` with proactive refresh.
pub(crate) struct GrpcAgentToolUpstream {
    session_id: SessionId,
    broker: Arc<dyn AgentToolBroker>,
    state: RwLock<SessionTokenState>,
}

impl GrpcAgentToolUpstream {
    pub(crate) fn new(
        session_id: SessionId,
        broker: Arc<dyn AgentToolBroker>,
        token: SecretString,
        expires_at: u64,
    ) -> Self {
        Self {
            session_id,
            broker,
            state: RwLock::new(SessionTokenState {
                token,
                issued_at: now_unix(),
                expires_at,
            }),
        }
    }

    async fn maybe_refresh(&self) {
        let should_refresh = {
            let guard = self.state.read().await;
            let ttl = guard.expires_at.saturating_sub(guard.issued_at).max(1);
            let threshold = guard.issued_at.saturating_add((ttl * 3) / 4);
            now_unix() >= threshold
        };
        if should_refresh {
            let _ = self.rotate().await;
        }
    }

    async fn rotate(&self) -> Result<(), ControlError> {
        let (token, expires_at) = self.broker.refresh(self.session_id).await?;
        let mut guard = self.state.write().await;
        guard.token = token;
        guard.issued_at = now_unix();
        guard.expires_at = expires_at;
        Ok(())
    }

    async fn send(&self, request: &AgentToolRpcRequest) -> Result<AgentToolRpcResponse, McpError> {
        self.maybe_refresh().await;
        let token = self.state.read().await.token.clone();
        match self.broker.rpc(&token, request).await {
            Ok(resp) => Ok(resp),
            Err(ControlError::Unauthorized) => {
                if self.rotate().await.is_ok() {
                    let fresh = self.state.read().await.token.clone();
                    return self
                        .broker
                        .rpc(&fresh, request)
                        .await
                        .map_err(|e| control_to_mcp(&e));
                }
                Err(McpError::Unauthorized)
            }
            Err(error) => Err(control_to_mcp(&error)),
        }
    }
}

#[async_trait]
impl AgentToolUpstream for GrpcAgentToolUpstream {
    async fn list_tools(&self) -> Result<Vec<AgentToolKind>, McpError> {
        match self.send(&AgentToolRpcRequest::ListTools).await? {
            AgentToolRpcResponse::Tools { tools } => Ok(tools),
            AgentToolRpcResponse::CallResult { .. } => {
                Err(McpError::Upstream("unexpected ListTools response".into()))
            }
        }
    }

    async fn call_tool(
        &self,
        tool: AgentToolKind,
        arguments: Value,
    ) -> Result<AgentToolRpcResponse, McpError> {
        self.send(&AgentToolRpcRequest::CallTool { tool, arguments })
            .await
    }
}

pub(crate) fn build_agent_tools_provider(
    session: SessionId,
    grant: Option<gatehouse_wire::AgentToolsLaunchGrant>,
    broker: Option<Arc<dyn AgentToolBroker>>,
    config: &AgentToolsControlConfig,
) -> Result<Option<orch_core::AgentToolsProvider>, crate::AssignmentFailure> {
    let Some(grant) = grant.filter(|g| g.enabled) else {
        return Ok(None);
    };
    let Some(broker) = broker else {
        tracing::warn!(session_id = %session, reason = "agent_tool_broker_unavailable", "session start failed");
        return Err(crate::AssignmentFailure::CredentialAccess);
    };
    Ok(Some(orch_core::AgentToolsProvider::Deferred(Arc::new(
        DeferredAgentToolsActivator {
            session,
            grant_id: grant.token_grant_id,
            broker,
            config: config.clone(),
        },
    ))))
}

struct DeferredAgentToolsActivator {
    session: SessionId,
    grant_id: RequestId,
    broker: Arc<dyn AgentToolBroker>,
    config: AgentToolsControlConfig,
}

#[async_trait]
impl orch_core::AgentToolsActivator for DeferredAgentToolsActivator {
    async fn activate(&self) -> Result<orch_core::AgentToolsSessionService, orch_core::CoreError> {
        let (token, expires_at) = self.broker.redeem(self.grant_id).await.map_err(|_| {
            tracing::warn!(session_id = %self.session, reason = "agent_tool_redeem_failed", "session start failed");
            orch_core::CoreError::Unauthorized("agent tool token redemption failed")
        })?;
        let upstream = Arc::new(GrpcAgentToolUpstream::new(
            self.session,
            Arc::clone(&self.broker),
            token.clone(),
            expires_at,
        ));
        let bridge_executable = self
            .config
            .bridge_executable
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or("gatehouse")
            .to_owned();
        Ok(orch_core::AgentToolsSessionService {
            upstream,
            direct_token: Some(token),
            direct_expires_at: Some(expires_at),
            direct_endpoint: self.config.endpoint.clone(),
            direct_ca_file: self.config.ca_file.clone(),
            bridge_executable,
        })
    }
}

fn control_to_mcp(error: &ControlError) -> McpError {
    match error {
        ControlError::Unauthorized => McpError::Unauthorized,
        ControlError::Invalid => McpError::Invalid("invalid RPC payload".into()),
        _ => McpError::Upstream(error.to_string()),
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
