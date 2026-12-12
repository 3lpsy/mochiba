//! Outbound orchestrator control connection and bounded assignment reconciliation.

mod agent_tools;
mod checkpoint_frames;
pub use agent_tools::{AgentToolBroker, AgentToolsControlConfig, RemoteAgentToolBroker};
pub use checkpoint_frames::{CheckpointFrames, MAX_INLINE_CHECKPOINT_BYTES, checkpoint_frames};
mod enrollment;
mod error;
mod grpc;
mod protocol;
mod protocol_validate;
mod reconcile;
mod spool;
mod transport;

pub use enrollment::{
    EnrollmentOptions, IdentityConnector, InstalledIdentity, RemoteCredentialBroker,
    enroll_identity, load_identity,
};
pub use error::ControlError;
pub use grpc::{
    AgentToolRpcFrame, EgressTunnelFrame, Enrollment, EnrollmentRequest, EnrollmentResponse,
    EnrollmentRpcRequest, Frame, GrpcConnector, RedeemAgentToolTokenRequest,
    RedeemAgentToolTokenResponse, RedeemRequest, RedeemResponse, RefreshAgentToolTokenRequest,
    RefreshAuthRequest, RefreshAuthResponse, RenewalRequest, TlsConfig,
};
pub use protocol::{
    ClientMessage, Heartbeat, MAX_EGRESS_TRAFFIC_BATCH, MAX_FRAME_BYTES, PROTOCOL_VERSION,
    ServerMessage,
};
pub use reconcile::{ControlLoop, ControlLoopConfig, ControlNetworkConfig};
pub use spool::SpoolIdentity;
pub use transport::{ControlConnection, ControlConnector};

mod filesystem;
pub use filesystem::{
    FilesystemFailure, FilesystemOutcome, MAX_FILESYSTEM_TRANSFER_BYTES, ensure_filesystem_request,
};

mod failure;
pub use failure::AssignmentFailure;

pub use enrollment::{
    AssetSourceFactory, RemoteAssetSourceFactory, RemoteSessionAttachments,
    RemoteWorkspaceArtifacts,
};
pub use grpc::{
    RemoteAssetBlobRequest, RemoteAssetBlobResponse, SessionAttachmentRequest,
    SessionAttachmentResponse, WorkspaceArtifactRequest, WorkspaceArtifactResponse,
    WorkspaceGitCredentialRequest,
};
