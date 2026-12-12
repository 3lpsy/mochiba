// Prost bindings for proto/control.proto. Field numbers are immutable within v1.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Frame {
    #[prost(uint32, tag = "1")]
    pub protocol_version: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub json: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub checkpoint_header: Vec<u8>,
    #[prost(uint32, optional, tag = "4")]
    pub checkpoint_index: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct EnrollmentRequest {
    #[prost(string, tag = "1")]
    pub machine_name: String,
    #[prost(bytes = "vec", tag = "2")]
    pub certificate_request_pem: Vec<u8>,
    #[prost(string, tag = "3")]
    pub bootstrap_token: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct EnrollmentResponse {
    #[prost(string, tag = "1")]
    pub enrollment_id: String,
    #[prost(string, tag = "2")]
    pub state: String,
    #[prost(bytes = "vec", tag = "3")]
    pub certificate_pem: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    pub ca_certificate_pem: Vec<u8>,
}

impl std::fmt::Debug for EnrollmentRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("EnrollmentRequest([REDACTED])")
    }
}
impl Drop for EnrollmentRequest {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.bootstrap_token.zeroize();
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RenewalRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub certificate_request_pem: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RedeemRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub lease_json: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct RedeemResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub secret_utf8: Vec<u8>,
}

impl std::fmt::Debug for RedeemResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RedeemResponse([REDACTED])")
    }
}
impl Drop for RedeemResponse {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.secret_utf8.zeroize();
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorkspaceArtifactRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub descriptor_json: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub offset: u64,
}
#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct WorkspaceArtifactResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub chunk: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub offset: u64,
}
impl std::fmt::Debug for WorkspaceArtifactResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkspaceArtifactResponse([REDACTED])")
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorkspaceGitCredentialRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub binding_json: Vec<u8>,
    #[prost(string, tag = "2")]
    pub connection_id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct RefreshAuthRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub metadata_json: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub auth_utf8: Vec<u8>,
}

impl std::fmt::Debug for RefreshAuthRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RefreshAuthRequest([REDACTED])")
    }
}
impl Drop for RefreshAuthRequest {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.auth_utf8.zeroize();
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RefreshAuthResponse {
    #[prost(uint64, tag = "1")]
    pub version: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoteAssetBlobRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub query_json: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct RemoteAssetBlobResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub content: Vec<u8>,
}

impl std::fmt::Debug for RemoteAssetBlobResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RemoteAssetBlobResponse([REDACTED])")
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RedeemAgentToolTokenRequest {
    #[prost(string, tag = "1")]
    pub token_grant_id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RefreshAgentToolTokenRequest {
    #[prost(string, tag = "1")]
    pub session_id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct RedeemAgentToolTokenResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub token_utf8: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub expires_at_unix_seconds: u64,
}

impl std::fmt::Debug for RedeemAgentToolTokenResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RedeemAgentToolTokenResponse([REDACTED])")
    }
}

impl Drop for RedeemAgentToolTokenResponse {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token_utf8.zeroize();
    }
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct AgentToolRpcFrame {
    #[prost(bytes = "vec", tag = "1")]
    pub token_utf8: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub payload_json: Vec<u8>,
}

impl std::fmt::Debug for AgentToolRpcFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AgentToolRpcFrame([REDACTED])")
    }
}

impl Drop for AgentToolRpcFrame {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token_utf8.zeroize();
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SessionAttachmentRequest {
    #[prost(string, tag = "1")]
    pub session_id: String,
    #[prost(string, tag = "2")]
    pub attachment_id: String,
    #[prost(uint64, tag = "3")]
    pub offset: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct SessionAttachmentResponse {
    #[prost(bytes = "vec", tag = "1")]
    pub chunk: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub offset: u64,
    #[prost(uint64, tag = "3")]
    pub total_size: u64,
}

impl std::fmt::Debug for SessionAttachmentResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionAttachmentResponse([REDACTED])")
    }
}

#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct EgressTunnelFrame {
    #[prost(uint64, tag = "1")]
    pub stream_id: u64,
    #[prost(string, tag = "2")]
    pub session_id: String,
    #[prost(uint32, tag = "3")]
    pub kind: u32,
    #[prost(uint32, tag = "4")]
    pub protocol: u32,
    #[prost(string, tag = "5")]
    pub target_host: String,
    #[prost(uint32, tag = "6")]
    pub target_port: u32,
    #[prost(uint32, tag = "7")]
    pub window_delta: u32,
    #[prost(string, tag = "8")]
    pub error_message: String,
    #[prost(bytes = "vec", tag = "9")]
    pub payload: Vec<u8>,
}

impl std::fmt::Debug for EgressTunnelFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EgressTunnelFrame")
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

impl Drop for EgressTunnelFrame {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.payload.zeroize();
    }
}

impl From<mochiba_egress_engine::TunnelFrame> for EgressTunnelFrame {
    fn from(mut frame: mochiba_egress_engine::TunnelFrame) -> Self {
        Self {
            stream_id: frame.stream_id,
            session_id: std::mem::take(&mut frame.session_id),
            kind: frame.kind.as_u32(),
            protocol: frame.protocol.as_u32(),
            target_host: std::mem::take(&mut frame.target_host),
            target_port: u32::from(frame.target_port),
            window_delta: frame.window_delta,
            error_message: std::mem::take(&mut frame.error_message),
            payload: std::mem::take(&mut frame.payload),
        }
    }
}

impl TryFrom<EgressTunnelFrame> for mochiba_egress_engine::TunnelFrame {
    type Error = crate::ControlError;

    fn try_from(mut frame: EgressTunnelFrame) -> Result<Self, Self::Error> {
        const MAX_TUNNEL_PAYLOAD_BYTES: usize = 128 * 1024;
        const MAX_WINDOW_DELTA: u32 = 2 * 1024 * 1024;
        if frame.payload.len() > MAX_TUNNEL_PAYLOAD_BYTES
            || frame.session_id.len() > 128
            || frame.target_host.len() > 255
            || frame.error_message.len() > 1024
            || frame.window_delta > MAX_WINDOW_DELTA
        {
            return Err(crate::ControlError::Invalid);
        }
        let kind = mochiba_egress_engine::TunnelFrameKind::from_u32(frame.kind)
            .ok_or(crate::ControlError::Invalid)?;
        let protocol = mochiba_egress_engine::TunnelProtocol::from_u32(frame.protocol)
            .ok_or(crate::ControlError::Invalid)?;
        let target_port =
            u16::try_from(frame.target_port).map_err(|_| crate::ControlError::Invalid)?;
        Ok(Self {
            stream_id: frame.stream_id,
            session_id: std::mem::take(&mut frame.session_id),
            kind,
            protocol,
            target_host: std::mem::take(&mut frame.target_host),
            target_port,
            window_delta: frame.window_delta,
            error_message: std::mem::take(&mut frame.error_message),
            payload: std::mem::take(&mut frame.payload),
        })
    }
}
