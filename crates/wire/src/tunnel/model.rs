use crate::{ActorId, RequestId, ServiceProtocol, SessionId};
use serde::{Deserialize, Serialize};

pub const MAX_TUNNEL_CHUNK_BYTES: usize = 65_536;
pub const MAX_TUNNEL_CREDIT_BYTES: u32 = 1_048_576;
pub const TUNNEL_INITIAL_WINDOW_BYTES: u32 = 512 * 1024;
pub const TUNNEL_CREDIT_REFILL_BYTES: u32 = 128 * 1024;
pub const MAX_PREVIEW_PATH_BYTES: usize = 512;
pub const MIN_PREVIEW_PORT: u16 = 1024;

/// Fixed, control-plane-selected destination for a session tunnel stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TunnelTarget {
    /// Session-scoped 127.0.0.1:<port> inside the session's execution boundary.
    SessionLoopback {
        port: u16,
        protocol: ServiceProtocol,
    },
    /// Control-plane pre-authorized service destination from SessionNetworkConfig.grants.
    ServiceGrant {
        tunnel_id: String,
        policy_id: String,
        policy_revision: u64,
        port: u16,
        protocol: ServiceProtocol,
    },
}

/// Ordered control, flow-control credit, and byte operations on an ephemeral tunnel stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TunnelOperation {
    Open {
        grant_id: RequestId,
        target: TunnelTarget,
        expires_at_unix_ms: u64,
    },
    Opened,
    Data {
        bytes: Vec<u8>,
    },
    /// Grants additional send window bytes to the peer for per-stream backpressure.
    Credit {
        bytes: u32,
    },
    Close {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Revoke {
        grant_id: RequestId,
    },
}

/// Ephemeral Gatehouse-to-orchestrator tunnel stream message. Never persisted or replayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TunnelRequest {
    pub stream_id: RequestId,
    pub session_id: SessionId,
    pub actor_id: ActorId,
    pub operation: TunnelOperation,
}

/// Ephemeral orchestrator-to-Gatehouse tunnel stream message. Never persisted or replayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TunnelEvent {
    pub stream_id: RequestId,
    pub session_id: SessionId,
    pub operation: TunnelOperation,
}

/// Request payload for `POST /api/v1/sessions/{id}/preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePreviewRequest {
    pub port: u16,
    #[serde(default)]
    pub path: Option<String>,
}

impl CreatePreviewRequest {
    pub fn normalized_path(&self) -> &str {
        self.path.as_deref().unwrap_or("/")
    }
}

/// Active authenticated browser preview lease returned by the preview HTTP API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewTunnel {
    pub preview_id: RequestId,
    pub session_id: SessionId,
    pub port: u16,
    pub path: String,
    pub url: String,
    pub created_at: u64,
    pub expires_at: u64,
}

/// Response payload for `GET /api/v1/sessions/{id}/preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewTunnelList {
    pub items: Vec<PreviewTunnel>,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}
