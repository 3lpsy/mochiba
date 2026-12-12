mod agent_tools;
mod client;
mod connection;
mod credentials;
mod egress_tunnel;
mod messages;
mod renewal;
#[cfg(test)]
pub(crate) use client::Propagate;
pub(crate) use egress_tunnel::ControlTunnelTransport;
pub use egress_tunnel::{EgressTunnelConnector, EgressTunnelStream};
pub use messages::{
    AgentToolRpcFrame, EgressTunnelFrame, EnrollmentRequest as EnrollmentRpcRequest,
    EnrollmentResponse, Frame, RedeemAgentToolTokenRequest, RedeemAgentToolTokenResponse,
    RedeemRequest, RedeemResponse, RefreshAgentToolTokenRequest, RefreshAuthRequest,
    RefreshAuthResponse, RenewalRequest,
};
mod tls;

pub use client::{Enrollment, EnrollmentRequest, GrpcConnector};
pub use tls::TlsConfig;

#[cfg(test)]
mod tests;

mod artifact;
mod attachment;
pub use messages::{
    SessionAttachmentRequest, SessionAttachmentResponse, WorkspaceArtifactRequest,
    WorkspaceArtifactResponse,
};

pub use messages::WorkspaceGitCredentialRequest;
pub use messages::{RemoteAssetBlobRequest, RemoteAssetBlobResponse};

mod git_credentials;
mod remote_asset;
