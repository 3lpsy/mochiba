//! Typed same-origin browser API methods routed through `mochiba-apiclient`.

mod error;
pub use error::ApiError;
mod attachments;
pub use attachments::{
    AttachmentList, UploadFuture, UploadHandle, attachment_download_url, attachment_upload_url,
    workspace_content_url,
};
mod credentials;
mod dto;
mod endpoints;
mod management;
mod providers;
pub use providers::*;
mod request;
mod transport;
pub use credentials::*;
pub use dto::*;
pub use gatehouse_wire as wire;
pub use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditPage, CredentialAuditRecord, CredentialAuditTargetKind,
};
pub use request::Client;

#[cfg(test)]
mod tests;

mod tokens;
pub use tokens::{ApiToken, ApiTokenPage, IssuedApiToken};

mod usage;
pub use usage::{
    ObservedCounter, ObservedTokens, Rate, RateCard, SessionUsage, UsageCoverage, UsageStream,
    UsageSummary,
};
mod usage_report;
pub use usage_report::{
    AccountBreakdown, BillingBucket, BillingMode, HarnessBreakdown, ModelBreakdown,
    ReportCoverageCounts, ReportScope, UsageReport, UsageReportQuery, UserBreakdown,
};

mod skills;
pub use skills::{RefetchSkillRequest, RefetchSkillResponse};

pub mod sse;
pub use sse::{
    CatalogStreamItem, EGRESS_STREAM_EVENTS, EgressStreamItem, EventSourceStream,
    SessionStreamItem, SseFrame, StreamFallback, StreamMode, TerminalStreamItem,
    catalog_stream_url, global_network_traffic_stream_url, parse_catalog_frame, parse_egress_frame,
    parse_session_frame, parse_terminal_frame, session_network_stream_url, session_stream_url,
    terminal_stream_url,
};

mod preferences;

mod profile_duplicate;
pub use profile_duplicate::DuplicateProfile;

mod conversations;
pub use conversations::*;

mod workspaces;
pub use gatehouse_workspace as workspace;
pub use workspaces::WorkspaceStart;

mod networking;
pub use networking::{
    GlobalTrafficFilter, NetworkPreview, NetworkPreviewDecision, NetworkPreviewResult,
};

mod mcp_servers;
pub use gatehouse_wire::{
    AcpAgentDescriptor, ExternalMcpServer, ExternalMcpTransport, McpEnvCredentialBinding,
    McpHeaderCredentialBinding,
};

mod workspace_git;
pub use workspace_git::{
    WorkspaceGitSupport, git_workspace_unavailable, managed_workspace_profiles,
    workspace_placement_unavailable,
};

mod followups;
mod labels;
pub use labels::{
    enforcement_scope_label, execution_mechanism_label, format_template_option,
    format_template_summary, harness_identity_label, runtime_backend_label,
    runtime_placement_label, worker_backend_label, worker_provisioner_label,
};
mod voice;
pub use voice::VoiceAudio;
mod workers;
pub use wire_workers::{WorkerBackend, WorkerLease, WorkerLeaseState, WorkerTemplate};

mod goals;
pub use goals::*;
mod forge;
mod notifications;

mod agent_tools;
pub use gatehouse_wire::{
    AgentSpawnedChildView, AgentToolAuditOutcome, AgentToolAuditPage, AgentToolAuditRecord,
    AgentToolKind, AgentToolLimits, AgentToolPolicy, CreateCrossSessionGrant,
    CrossSessionAccessGrant, CrossSessionGrantPage, CrossSessionPermission, CrossSessionScope,
    SessionAgentToolOverride, SessionAgentToolsView, SessionSpawnLineage,
};
mod preview;
pub use gatehouse_wire::{CreatePreviewRequest, PreviewTunnel, PreviewTunnelList};
mod workflows;
