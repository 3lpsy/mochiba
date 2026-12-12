use async_trait::async_trait;
use gatehouse_wire::{EgressTrafficEvent, NetworkPromptOutcome, ServiceProtocol, SessionId};
use tokio::sync::mpsc;
use zeroize::Zeroize;

use crate::{EgressError, TunnelFrame};

/// Zeroizing container for a resolved secret value; never prints raw bytes in Debug.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedSecret {
    bytes: Vec<u8>,
}

impl ResolvedSecret {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    pub fn from_string(value: String) -> Self {
        Self {
            bytes: value.into_bytes(),
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn as_str(&self) -> Result<&str, EgressError> {
        std::str::from_utf8(&self.bytes)
            .map_err(|_| EgressError::SecretUnavailable("secret is not valid UTF-8".into()))
    }
}

impl std::fmt::Debug for ResolvedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResolvedSecret([REDACTED])")
    }
}

impl Drop for ResolvedSecret {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

/// Resolves policy credential slots to live secret bytes for an active session.
#[async_trait]
pub trait SecretResolver: Send + Sync {
    async fn resolve(
        &self,
        session_id: SessionId,
        credential_slot: &str,
    ) -> Result<ResolvedSecret, EgressError>;

    async fn revoke_session(&self, _session_id: SessionId) {}

    async fn revoke_credentials(&self, _session_id: SessionId, _credential_ids: &[String]) {}
}

/// Non-blocking telemetry sink for egress traffic and SSH signing events.
#[async_trait]
pub trait EgressEventSink: Send + Sync {
    async fn record(&self, event: EgressTrafficEvent);
}

/// Context provided to an interactive network prompt broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptDecisionRequest {
    pub session_id: SessionId,
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    pub resolved_addresses: Vec<String>,
    pub policy_id: String,
    pub policy_revision: u64,
    pub policy_label: Option<String>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub git_host_alias: Option<String>,
}

/// Coordinates interactive `Prompt` decisions in either Tier 1 or Tier 2 placement.
#[async_trait]
pub trait PromptDecider: Send + Sync {
    async fn decide(
        &self,
        request: PromptDecisionRequest,
    ) -> Result<NetworkPromptOutcome, EgressError>;
}

/// Transport-agnostic opener for Tier 2 bidirectional `TunnelFrame` streams.
#[async_trait]
pub trait EgressTunnelTransport: Send + Sync {
    async fn open_tunnel(
        &self,
    ) -> Result<(mpsc::Sender<TunnelFrame>, mpsc::Receiver<TunnelFrame>), EgressError>;
}
