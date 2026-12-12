use gatehouse_wire::{
    ActorId, ApprovalPolicy, ExecutionTarget, FilesystemRequest, FilesystemResponse, HarnessKind,
    ProfileId, RequestId, ResolvedAsset, RuntimeCapability, RuntimeConstraints, SessionAction,
    SessionId, StartSessionEnvelope, UsageObservation,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub actor_id: ActorId,
    pub is_admin: bool,
    pub profiles: BTreeSet<ProfileId>,
    pub targets: BTreeSet<String>,
}
#[derive(Clone, Deserialize)]
pub struct AuthState {
    pub principal: Principal,
    pub csrf_token: String,
    #[serde(default)]
    pub rum: serde_json::Value,
}
impl std::fmt::Debug for AuthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthState")
            .field("principal", &self.principal)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct AuthResult {
    pub authenticated: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog<T> {
    pub items: Vec<Document<T>>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document<T> {
    pub id: String,
    pub revision: u64,
    pub value: T,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Versioned<T> {
    pub revision: u64,
    pub value: T,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision<T> {
    pub expected_revision: Option<u64>,
    pub value: T,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub harnesses: BTreeSet<HarnessKind>,
    pub workspace_roots: Vec<String>,
    pub execution: ExecutionTarget,
    pub runtime: RuntimeConstraints,
    pub enabled: bool,
    pub max_sessions: u32,
    pub allowed_actions: BTreeSet<SessionAction>,
    pub approval_policies: BTreeSet<ApprovalPolicy>,
    #[serde(default)]
    pub skill_ids: BTreeSet<String>,
    #[serde(default)]
    pub secret_bindings: Vec<gatehouse_wire::ProfileSecretBinding>,
    #[serde(default)]
    pub tunnel_ids: BTreeSet<String>,
    #[serde(default)]
    pub assets: Vec<ResolvedAsset>,
    #[serde(default)]
    pub agent_tools: gatehouse_wire::AgentToolPolicy,
    #[serde(default)]
    pub allowed_mcp_server_ids: BTreeSet<String>,
    #[serde(default)]
    pub acp_agent_ids: BTreeSet<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // Independent API machine state and capability flags.
pub struct Machine {
    #[serde(default)]
    pub runtime_backend: Option<gatehouse_wire::RuntimeBackend>,
    #[serde(default)]
    pub runtime_report: Option<gatehouse_wire::RuntimeReport>,
    pub id: String,
    pub profile_id: ProfileId,
    pub is_revoked: bool,
    pub is_draining: bool,
    pub last_heartbeat: u64,
    pub capacity: u32,
    pub capabilities: BTreeSet<RuntimeCapability>,
    #[serde(default)]
    pub workspace_git_origins: BTreeSet<String>,
    #[serde(default)]
    pub is_workspace_git_credentials_available: bool,
    #[serde(default)]
    pub is_workspace_git_ssh_known_hosts_available: bool,
    #[serde(default)]
    pub supports_staged_git_workspaces: bool,
    #[serde(default)]
    pub shared_storage_ids: BTreeSet<String>,
    #[serde(default)]
    pub acp_agents: Vec<gatehouse_wire::AcpAgentDescriptor>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub profile_id: ProfileId,
    pub harness: HarnessKind,
    pub workspace: String,
    #[serde(default)]
    pub workspace_label: Option<String>,
    pub status: String,
    pub last_sequence: u64,
    #[serde(default)]
    pub end_status: Option<SessionEndStatus>,
    pub title: String,
    pub archived: bool,
    #[serde(default)]
    pub section: gatehouse_wire::ThreadSection,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub parent_session_id: Option<SessionId>,
    #[serde(default)]
    pub spawn_depth: u8,
    #[serde(default)]
    pub spawned_by_agent: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionEndStatus {
    Ending,
    Ended,
    RetryRequired,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub start: StartSessionEnvelope,
    pub status: String,
    #[serde(default)]
    pub failure_reason: Option<String>,
    pub last_sequence: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMetadata {
    pub expected_revision: u64,
    pub title: String,
    pub archived: bool,
    #[serde(default)]
    pub section: gatehouse_wire::ThreadSection,
    #[serde(default)]
    pub project: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Accepted {
    pub accepted: bool,
}
#[derive(Debug, Clone, Deserialize)]
pub struct FilesystemRecord {
    pub request: FilesystemRequest,
    pub machine_id: String,
    pub runtime_epoch: Option<RequestId>,
    pub sequence: u64,
    pub outcome: Option<FilesystemOutcome>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct UsagePage {
    pub observations: Vec<UsageObservation>,
    #[serde(default)]
    pub account_observations: Vec<gatehouse_wire::AccountUsageObservation>,
    pub next: Option<String>,
    pub session_status: String,
    pub provider_spend: Option<serde_json::Value>,
    pub coverage: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalOpen {
    pub terminal_id: RequestId,
    pub columns: u16,
    pub rows: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalInput {
    pub request_id: RequestId,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalResize {
    pub request_id: RequestId,
    pub columns: u16,
    pub rows: u16,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalChunk {
    pub sequence: u64,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct TerminalOutput {
    #[serde(default)]
    pub is_running: bool,
    #[serde(default)]
    pub history_lost: bool,
    pub chunks: Vec<TerminalChunk>,
    pub next: u64,
    pub is_closed: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BrowserConfig {
    pub local_login: bool,
    pub oidc: bool,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FilesystemOutcome {
    Success { response: FilesystemResponse },
    Failed { reason: FilesystemFailure },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemFailure {
    Denied,
    Conflict,
    Unsupported,
    Unavailable,
    Indeterminate,
    Expired,
    TooLarge,
}

pub use gatehouse_wire::{MessageImage, MessagePage, UserMessage};
