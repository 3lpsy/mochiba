//! Transport-safe Gatehouse contracts and their structural validation.

mod attachment;
pub use attachment::{
    AttachmentKind, MAX_ATTACHMENT_FILE_BYTES, MAX_ATTACHMENT_IMAGE_BYTES,
    MAX_ATTACHMENT_IMAGE_DIMENSION, MAX_ATTACHMENT_PREVIEW_BYTES, MAX_FILESYSTEM_CHUNK_BYTES,
    MAX_INLINE_PROVIDER_IMAGES, MAX_INLINE_TEXT_PASTE_BYTES, MAX_MESSAGE_ATTACHMENTS,
    MAX_WORKSPACE_UPLOAD_BYTES, MessageAttachment, STAGED_ATTACHMENTS_DIR, SessionAttachment,
    is_valid_attachment_filename, is_valid_media_type, is_valid_sha256_hex,
    is_valid_staged_attachment_path,
};

mod assets;
mod credential_audit;
mod credentials;
mod error;
mod harness;
mod identifiers;
mod network;
pub use network::{
    DestinationPattern, EgressAction, EgressAuditMode, EgressMatch, EgressPlacement,
    EgressPresetSummary, EgressRule, EgressSimulateRequest, EgressSimulateResult,
    EgressTrafficDecision, EgressTrafficEvent, GitSshMatch, HttpMethod, InjectionPlacement,
    InjectionSpec, NetworkPolicy, NetworkPolicyMode, NetworkPromptOutcome, NetworkRule,
    PathPattern, PromoteTrafficRuleRequest, ResolvedEgressBinding, ServiceGrant, ServiceProtocol,
    SessionNetworkConfig, SimulatePolicyRequest, SshHostKeyProbeRequest, SshHostKeyProbeResult,
    SshKeyPurpose, UpstreamProxyConfig, UpstreamProxyKind,
};
mod session;
mod session_messages;
pub use session_messages::{MessageImage, MessagePage, UserMessage};
mod usage;
mod validation;
pub use usage::{
    AccountUsageObservation, AccountUsageState, AccountUsageWindow, CounterMode, TokenCounts,
    UsageObservation, UsageSource,
};

pub use assets::{
    AssetKind, AssetPlacement, MAX_ASSET_BYTES, MAX_ASSET_COLLECTION_BYTES, RemoteAssetBlobQuery,
    RemoteAssetDescriptor, ResolvedAsset,
};
pub use credential_audit::{
    CredentialAuditAction, CredentialAuditPage, CredentialAuditRecord, CredentialAuditTargetKind,
    MAX_AUDIT_DETAIL_BYTES, MAX_AUDIT_GRANT_ID_BYTES, MAX_AUDIT_TARGET_ID_BYTES,
};
pub use credentials::{
    AuthRefreshMetadata, CredentialDeliveryMode, CredentialLease, CredentialOwner,
    CredentialPurpose, CredentialSubject, PlaceholderFormat,
};
pub use error::{ValidationErrors, Violation};
pub use harness::{
    ApprovalDecision, ApprovalPolicy, CommandDelivery, Effort, HarnessCapabilities, HarnessCommand,
    HarnessEvent, HarnessKind, HarnessOptions, PlanningMethod, ProviderEndpoint, ProviderSessionId,
    SessionAction, SessionStatus,
};
pub use identifiers::{ActorId, CommandId, ProfileId, RequestId, SessionId, TurnId};
pub use session::{
    CommandEnvelope, EventEnvelope, ExecutionTarget, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest,
};
pub use validation::EnsureValid;

#[cfg(test)]
mod tests;

mod filesystem;
pub use filesystem::{
    ChangedFile, FilesystemEntry, FilesystemOperation, FilesystemPermission, FilesystemRequest,
    FilesystemResponse, MAX_FILESYSTEM_LIST_ENTRIES, MAX_FILESYSTEM_READ_BYTES,
    is_protected_workspace_name,
};

mod runtime;
pub use runtime::{
    EnforcementScope, ExecutionMechanism, HarnessIdentityMode, MAX_RUNTIME_LIMITATION_BYTES,
    MAX_RUNTIME_LIMITATIONS, NetworkAccess, RuntimeBackend, RuntimeCapability, RuntimeConstraints,
    RuntimePlacement, RuntimeReport,
};

mod terminal;
pub use terminal::{
    TERMINALS_PER_SESSION, TerminalEnvelope, TerminalEvent, TerminalOperation, TerminalRequest,
};

mod image;
pub use image::{ImageAttachment, MAX_IMAGE_BYTES};

mod editor;
pub use editor::{EditorEvent, EditorOperation, EditorRequest};

mod tunnel;
pub use tunnel::{
    CreatePreviewRequest, MAX_PREVIEW_PATH_BYTES, MAX_TUNNEL_CHUNK_BYTES, MAX_TUNNEL_CREDIT_BYTES,
    MIN_PREVIEW_PORT, PreviewTunnel, PreviewTunnelList, TUNNEL_CREDIT_REFILL_BYTES,
    TUNNEL_INITIAL_WINDOW_BYTES, TunnelEvent, TunnelOperation, TunnelRequest, TunnelTarget,
    is_valid_preview_path, is_valid_preview_url,
};

mod skills;
pub use skills::{
    AssetFetchStatus, AssetRefreshPolicy, CachedAssetFile, CachedSkill, SkillDefinition,
    SkillSource,
};

mod preferences;
pub use preferences::{MyAccount, UserPreferences, UserPreferencesRecord};

mod ai_credentials;
pub use ai_credentials::{
    AiCredentialBinding, AiCredentialKind, ProviderConnection, ProviderProtocol,
};

mod bedrock;
pub use bedrock::{BedrockConfig, is_valid_aws_region};

mod profile_secrets;
pub use profile_secrets::{ProfileSecretBinding, is_valid_credential_slot};

mod workspace_binding;
pub use workspace_binding::WorkspaceBinding;

pub use network::{NetworkPolicyDefinition, TlsInspection, TunnelDefinition, TunnelRoute};

mod workspace_git;
pub use workspace_git::{
    WorkspaceGitCredential, WorkspaceGitSource, WorkspacePrepared, workspace_git_origin,
};
mod workspace_git_trust;
pub use workspace_git_trust::{
    MAX_CA_CERTIFICATES, MAX_GIT_TRUST_BYTES, MAX_SSH_KNOWN_HOSTS_LINES, ensure_ca_pem,
    ensure_ssh_known_hosts,
};

mod git_credentials;
pub use git_credentials::{
    GitCredentialBinding, GitCredentialKind, GitCredentialValue, canonical_git_repository,
    git_credential_recipient,
};

mod workspace_artifact;
pub use workspace_artifact::{
    WORKSPACE_ARTIFACT_CHUNK_BYTES, WorkspaceGitArtifact, WorkspaceGitManifest,
};

mod notifications;
pub use notifications::{
    NotificationEvent, NotificationMethod, NotificationRequest, NotificationRule,
    NotificationSettings, SessionNotification,
};
mod notification_destinations;
pub use notification_destinations::{
    NotificationAuthMode, NotificationDestinationInput, NotificationDestinationKind,
    NotificationDestinationRecord, NotificationDestinationSource, NotificationTestResult,
};

mod web_push;
pub use web_push::{
    CreateWebPushSubscriptionRequest, MAX_PUSH_ENDPOINT_LEN, MAX_PUSH_LABEL_LEN,
    MAX_PUSH_PAYLOAD_BYTES, MAX_PUSH_SUBSCRIPTIONS_PER_USER, PUSH_AUTH_BYTES, PUSH_P256DH_BYTES,
    WebPushConfigResponse, WebPushEventKind, WebPushPayload, WebPushSubscriptionKeys,
    WebPushSubscriptionListResponse, WebPushSubscriptionSummary, WebPushTestResponse,
};

mod speech_text;
pub use speech_text::{
    DEFAULT_FIRST_SPEECH_CHUNK_CHARS, DEFAULT_SPEECH_CHUNK_CHARS, DEFAULT_SPEECH_MAX_TOTAL_CHARS,
    SpeechTextOptions, chunk_for_speech, sanitize_for_speech,
};

mod voice;
pub use voice::{
    MAX_TRANSCRIPT_BYTES, MAX_TTS_AUDIO_BYTES, MAX_TTS_SPEED, MAX_TTS_TEXT_BYTES,
    MAX_TTS_TEXT_CHARS, MAX_TTS_VOICE_LEN, MAX_TTS_VOICES, MAX_VOICE_BYTES, MIN_TTS_SPEED,
    VoiceCapabilities, VoiceClip, VoiceFormat, VoiceSpeakRequest, VoiceSpeechFormat,
    VoiceTranscript, is_valid_voice_name,
};

mod threads;
pub use threads::{ThreadSearchHit, ThreadSearchPage, ThreadSection};

mod text_attachment;
pub use text_attachment::{
    MAX_ATTACHMENTS, MAX_RICH_MESSAGE_BYTES, MAX_RICH_TEXT_BYTES, MAX_TEXT_FILE_BYTES,
    TextAttachment, message_with_files,
};

mod followups;
pub use followups::{FollowupDelivery, FollowupRequest, QueuedFollowup};

mod git_ref;
pub use git_ref::{GitWorktree, is_git_ref};

mod git;
pub use git::{GitCommit, GitFileStat, GitOperation, GitRange, GitResult, is_git_oid};

mod forge;
pub use forge::{
    ForgeAction, ForgeKind, ForgePermission, ForgeSubmission, PullRequest, PullRequests,
    PullReview, ReviewPatch,
};
mod git_connections;
pub use git_connections::{
    GitConnectionInput, GitConnectionRecord, GitConnectionSource, PublishRepositoryRequest,
    PublishRepositoryResponse, forge_host_recipient, forge_host_recipients, is_git_host_affinity,
};
mod ssrf;
pub use ssrf::{is_private_domain, is_public_ip};

mod acp;
pub use acp::{
    AcpAgentDescriptor, MAX_ACP_AGENT_ID_BYTES, MAX_ACP_AGENT_LABEL_BYTES, MAX_ACP_AGENTS,
    is_valid_acp_agent_id,
};

mod mcp_servers;
pub use mcp_servers::{
    DEFAULT_MCP_TIMEOUT_SECONDS, ExternalMcpEnvLease, ExternalMcpHeaderLease,
    ExternalMcpLaunchDescriptor, ExternalMcpServer, ExternalMcpTransport,
    MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE, MAX_MCP_COMMAND_BYTES, MAX_MCP_CREDENTIAL_BINDINGS,
    MAX_MCP_DESCRIPTION_BYTES, MAX_MCP_HEADER_NAME_BYTES, MAX_MCP_HEADER_PREFIX_BYTES,
    MAX_MCP_ID_BYTES, MAX_MCP_NAME_BYTES, MAX_MCP_STDIO_ARG_BYTES, MAX_MCP_STDIO_ARGS,
    MAX_MCP_STDIO_TOTAL_ARG_BYTES, MAX_MCP_TIMEOUT_SECONDS, MAX_MCP_TOOL_FILTER_ENTRIES,
    MAX_MCP_TOOL_NAME_BYTES, MAX_MCP_URL_BYTES, MIN_MCP_TIMEOUT_SECONDS, McpEnvCredentialBinding,
    McpHeaderCredentialBinding, RESERVED_MCP_SERVER_ID, canonical_ip, default_mcp_timeout_seconds,
    ensure_external_mcp_url_safe, ensure_safe_stdio_command, is_reserved_mcp_env_name,
    is_reserved_runtime_env_name, is_valid_mcp_header_name, is_valid_mcp_server_id,
    is_valid_mcp_tool_name, is_valid_portable_env_name, mcp_header_env_name,
};

mod agent_tools;
pub use agent_tools::{
    AgentSpawnedChildView, AgentToolAuditOutcome, AgentToolAuditPage, AgentToolAuditRecord,
    AgentToolKind, AgentToolLimits, AgentToolPolicy, AgentToolRpcRequest, AgentToolRpcResponse,
    AgentToolTokenRefreshResponse, AgentToolsLaunchGrant, CreateCrossSessionGrant,
    CrossSessionAccessGrant, CrossSessionGrantPage, CrossSessionPermission, CrossSessionScope,
    MAX_ACTIVE_CHILDREN_CEILING, MAX_AGENT_TOOL_AUDIT_CODE, MAX_AGENT_TOOL_AUDIT_PATH,
    MAX_ALLOWED_TARGETS, MAX_CALLS_PER_MINUTE_CEILING, MAX_CROSS_SESSION_GRANT_TTL_SECONDS,
    MAX_SPAWN_DEPTH_CEILING, MAX_TOOL_TOKEN_TTL_SECONDS, MAX_TOTAL_SPAWNS_CEILING,
    MIN_CROSS_SESSION_GRANT_TTL_SECONDS, MIN_TOOL_TOKEN_TTL_SECONDS, SessionAgentToolOverride,
    SessionAgentToolsView, SessionSpawnLineage, approval_policy_rank, is_valid_template_segment,
    strictest_approval_policy,
};
