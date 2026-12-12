use gatehouse_wire::{
    ActorId, ExecutionTarget, HarnessKind, ProfileId, RuntimeConstraints, SessionId,
    StartSessionEnvelope,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    pub actor_id: ActorId,
    pub is_admin: bool,
    pub profiles: BTreeSet<ProfileId>,
    pub targets: BTreeSet<String>,
}
impl Principal {
    pub fn ensure_valid(&self) -> Result<(), crate::ServerError> {
        use gatehouse_wire::EnsureValid;
        self.actor_id
            .ensure_valid()
            .map_err(|_| crate::ServerError::Invalid)?;
        if self.profiles.len() > 256
            || self
                .targets
                .iter()
                .any(|target| !ExecutionTarget::GRANT_NAMES.contains(&target.as_str()))
        {
            return Err(crate::ServerError::Invalid);
        }
        for profile in &self.profiles {
            profile
                .ensure_valid()
                .map_err(|_| crate::ServerError::Invalid)?;
        }
        Ok(())
    }
    pub fn is_target_allowed(&self, execution: &ExecutionTarget) -> bool {
        self.is_admin || self.targets.contains(execution.grant_name())
    }

    pub fn ensure_admin(&self) -> Result<(), crate::ServerError> {
        if self.is_admin {
            Ok(())
        } else {
            Err(crate::ServerError::Forbidden)
        }
    }
    pub fn is_profile_allowed(&self, id: ProfileId) -> bool {
        self.is_admin || self.profiles.contains(&id)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub tunnel_ids: BTreeSet<String>,
    pub id: ProfileId,
    pub name: String,
    pub harnesses: BTreeSet<HarnessKind>,
    pub workspace_roots: Vec<String>,
    pub execution: ExecutionTarget,
    pub runtime: RuntimeConstraints,
    pub enabled: bool,
    pub max_sessions: u32,
    pub allowed_actions: BTreeSet<gatehouse_wire::SessionAction>,
    pub approval_policies: BTreeSet<gatehouse_wire::ApprovalPolicy>,
    #[serde(default)]
    pub skill_ids: BTreeSet<String>,
    #[serde(default)]
    pub secret_bindings: Vec<gatehouse_wire::ProfileSecretBinding>,
    #[serde(default)]
    pub assets: Vec<gatehouse_wire::ResolvedAsset>,
    #[serde(default)]
    pub agent_tools: gatehouse_wire::AgentToolPolicy,
    #[serde(default)]
    pub allowed_mcp_server_ids: BTreeSet<String>,
    #[serde(default)]
    pub acp_agent_ids: BTreeSet<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // Independent persisted machine state and capability flags.
pub struct Machine {
    #[serde(default)]
    pub runtime_backend: Option<gatehouse_wire::RuntimeBackend>,
    #[serde(default)]
    pub runtime_report: Option<gatehouse_wire::RuntimeReport>,
    #[serde(default)]
    pub workspace_git_origins: Vec<String>,
    #[serde(default)]
    pub is_workspace_git_credentials_available: bool,
    #[serde(default)]
    pub is_workspace_git_ssh_known_hosts_available: bool,
    #[serde(default)]
    pub supports_staged_git_workspaces: bool,
    #[serde(default)]
    pub shared_storage_roots: BTreeMap<String, String>,
    pub id: String,
    pub profile_id: ProfileId,
    pub deployment_id: Option<String>,
    pub fingerprint: String,
    pub expires_at: u64,
    pub is_revoked: bool,
    pub is_draining: bool,
    pub last_heartbeat: u64,
    pub runtime_epoch: Option<gatehouse_wire::RequestId>,
    #[serde(default)]
    pub connection_id: Option<gatehouse_wire::RequestId>,
    pub capacity: u32,
    #[serde(default)]
    pub capabilities: BTreeSet<gatehouse_wire::RuntimeCapability>,
    #[serde(default)]
    pub acp_agents: Vec<gatehouse_wire::AcpAgentDescriptor>,
    pub next_assignment: u64,
    pub acknowledged_assignment: u64,
    pub received_events: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub start: StartSessionEnvelope,
    pub status: String,
    #[serde(default)]
    pub failure_reason: Option<String>,
    pub last_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_worker_sequence: Option<u64>,
    #[serde(default)]
    pub started_runtime_epoch: Option<gatehouse_wire::RequestId>,
    #[serde(default)]
    pub credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    #[serde(default)]
    pub profile_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    #[serde(default)]
    pub remote_assets: Vec<gatehouse_wire::RemoteAssetDescriptor>,
    #[serde(default)]
    pub remote_asset_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    #[serde(default)]
    pub external_mcp_servers: Vec<gatehouse_wire::ExternalMcpServer>,
    #[serde(default)]
    pub external_mcp_credential_requests: Vec<gatehouse_vault::LeaseRequest>,
    #[serde(default)]
    pub inline_catalog_asset_count: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revocation_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation_reason: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pending_network_prompts: BTreeSet<gatehouse_wire::RequestId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_pending_tool_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_approval_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<SessionId>,
    #[serde(default)]
    pub spawn_depth: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spawned_by_agent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_auth_epoch: Option<u64>,
    #[serde(default)]
    pub egress_placement: gatehouse_wire::EgressPlacement,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub egress_credential_ids: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision<T> {
    pub expected_revision: Option<u64>,
    pub value: T,
}
#[derive(Serialize, Deserialize)]
pub struct Versioned<T> {
    pub revision: u64,
    pub value: T,
}
