use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// Protocol carried inside a multiplexed egress tunnel stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelProtocol {
    HttpConnect,
    PlainHttp,
    Socks5,
    SshAgent,
    TcpTunnel,
}

impl TunnelProtocol {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::HttpConnect => 1,
            Self::PlainHttp => 2,
            Self::Socks5 => 3,
            Self::SshAgent => 4,
            Self::TcpTunnel => 5,
        }
    }

    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::HttpConnect),
            2 => Some(Self::PlainHttp),
            3 => Some(Self::Socks5),
            4 => Some(Self::SshAgent),
            5 => Some(Self::TcpTunnel),
            _ => None,
        }
    }
}

/// Control or payload frame kind on a multiplexed egress tunnel stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelFrameKind {
    Open,
    Data,
    Close,
    Error,
    WindowUpdate,
    Fin,
}

impl TunnelFrameKind {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Open => 1,
            Self::Data => 2,
            Self::Close => 3,
            Self::Error => 4,
            Self::WindowUpdate => 5,
            Self::Fin => 6,
        }
    }

    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::Open),
            2 => Some(Self::Data),
            3 => Some(Self::Close),
            4 => Some(Self::Error),
            5 => Some(Self::WindowUpdate),
            6 => Some(Self::Fin),
            _ => None,
        }
    }
}

/// Transport-agnostic multiplexed frame carried between a Tier 2 forwarder and Gatehouse.
#[derive(Clone, PartialEq, Eq)]
pub struct TunnelFrame {
    pub stream_id: u64,
    pub session_id: String,
    pub kind: TunnelFrameKind,
    pub protocol: TunnelProtocol,
    pub target_host: String,
    pub target_port: u16,
    pub window_delta: u32,
    pub error_message: String,
    pub payload: Vec<u8>,
}

impl std::fmt::Debug for TunnelFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelFrame")
            .field("stream_id", &self.stream_id)
            .field("session_id", &self.session_id)
            .field("kind", &self.kind)
            .field("protocol", &self.protocol)
            .field("target_host", &self.target_host)
            .field("target_port", &self.target_port)
            .field("window_delta", &self.window_delta)
            .field("error_message", &self.error_message)
            .field("payload_len", &self.payload.len())
            .finish_non_exhaustive()
    }
}

impl Drop for TunnelFrame {
    fn drop(&mut self) {
        self.payload.zeroize();
    }
}
