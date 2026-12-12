use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    CommandEnvelope, EnsureValid, EventEnvelope, RuntimeCapability, StartSessionEnvelope,
};
use serde::{Deserialize, Serialize};

use crate::ControlError;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_EGRESS_TRAFFIC_BATCH: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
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
    pub orchestrator_id: String,
    pub version: String,
    pub capabilities: BTreeSet<RuntimeCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acp_agents: Vec<gatehouse_wire::AcpAgentDescriptor>,
    pub capacity: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Editor(gatehouse_wire::EditorEvent),
    Tunnel(gatehouse_wire::TunnelEvent),
    Terminal(gatehouse_wire::TerminalEnvelope),
    Hello {
        heartbeat: Heartbeat,
        acknowledged_assignment: u64,
        runtime_epoch: gatehouse_wire::RequestId,
    },
    Heartbeat(Heartbeat),
    AssignmentResult {
        sequence: u64,
        is_success: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<crate::AssignmentFailure>,
    },
    FilesystemResult {
        sequence: u64,
        request_id: gatehouse_wire::RequestId,
        outcome: crate::FilesystemOutcome,
    },
    TurnCheckpoint {
        sequence: u64,
        envelope: EventEnvelope,
        workspace: mochiba_checkpoint::PackedWorkspace,
    },
    Event {
        sequence: u64,
        envelope: EventEnvelope,
    },
    EgressTrafficBatch {
        session_id: gatehouse_wire::SessionId,
        events: Vec<gatehouse_wire::EgressTrafficEvent>,
        #[serde(default)]
        dropped: u64,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    SessionLifecycle {
        sequence: u64,
        expires_at_unix_seconds: u64,
        actor_id: gatehouse_wire::ActorId,
        session_id: gatehouse_wire::SessionId,
        is_suspended: bool,
    },
    Editor(gatehouse_wire::EditorRequest),
    Tunnel(gatehouse_wire::TunnelRequest),
    Terminal(gatehouse_wire::TerminalRequest),
    Start {
        sequence: u64,
        expires_at_unix_seconds: u64,
        envelope: Box<StartSessionEnvelope>,
        #[serde(default)]
        workspace_from: Option<gatehouse_wire::SessionId>,
        #[serde(default)]
        workspace: Option<gatehouse_wire::WorkspaceBinding>,
        #[serde(default)]
        credentials: Vec<gatehouse_wire::CredentialLease>,
        #[serde(default)]
        remote_assets: Vec<gatehouse_wire::RemoteAssetDescriptor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<Box<gatehouse_wire::SessionNetworkConfig>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_tools: Option<gatehouse_wire::AgentToolsLaunchGrant>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        external_mcp_servers: Vec<gatehouse_wire::ExternalMcpLaunchDescriptor>,
        /// The W3C parent of the request that queued the start, so the orchestrator's work
        /// joins its trace. Ids only; absent with tracing off.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        traceparent: Option<String>,
    },
    Command {
        sequence: u64,
        expires_at_unix_seconds: u64,
        envelope: CommandEnvelope,
        /// As for `Start`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        traceparent: Option<String>,
    },
    Filesystem {
        sequence: u64,
        expires_at_unix_seconds: u64,
        request: gatehouse_wire::FilesystemRequest,
        /// As for `Start`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        traceparent: Option<String>,
    },
    AcknowledgeEvents {
        through_sequence: u64,
    },
    RevokeSessionCredentials {
        session_id: gatehouse_wire::SessionId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        credential_ids: Vec<String>,
    },
    SessionNetworkDelta {
        session_id: gatehouse_wire::SessionId,
        rule: gatehouse_wire::EgressRule,
    },
    Drain,
}

impl ServerMessage {
    pub fn ensure_valid(&self) -> Result<(), ControlError> {
        match self {
            Self::SessionLifecycle {
                sequence,
                expires_at_unix_seconds,
                actor_id,
                session_id,
                ..
            } => {
                ensure_sequence(*sequence, *expires_at_unix_seconds)?;
                actor_id.ensure_valid().map_err(|_| ControlError::Invalid)?;
                session_id.ensure_valid().map_err(|_| ControlError::Invalid)
            }
            Self::Editor(request) => request.ensure_valid().map_err(|_| ControlError::Invalid),
            Self::Tunnel(request) => request.ensure_valid().map_err(|_| ControlError::Invalid),
            Self::Terminal(request) => request.ensure_valid().map_err(|_| ControlError::Invalid),
            Self::Start {
                sequence,
                expires_at_unix_seconds,
                envelope,
                credentials,
                remote_assets,
                workspace_from,
                workspace,
                network,
                agent_tools,
                external_mcp_servers,
                traceparent,
            } => {
                ensure_sequence(*sequence, *expires_at_unix_seconds)?;
                ensure_traceparent(traceparent.as_deref())?;
                if let Some(parent) = workspace_from {
                    parent.ensure_valid().map_err(|_| ControlError::Invalid)?;
                }
                if let Some(workspace) = workspace {
                    workspace
                        .ensure_valid()
                        .map_err(|_| ControlError::Invalid)?;
                    if workspace.actor_id != envelope.actor_id
                        || workspace.profile_id != envelope.request.profile_id
                        || workspace.session_id != envelope.request.session_id
                        || workspace.path != envelope.request.workspace
                    {
                        return Err(ControlError::Invalid);
                    }
                }
                if credentials.len() > 128 {
                    return Err(ControlError::Invalid);
                }
                for lease in credentials {
                    lease.ensure_valid().map_err(|_| ControlError::Invalid)?;
                }
                ensure_remote_assets(envelope, remote_assets)?;
                ensure_start_network(envelope, network.as_deref())?;
                if let Some(grant) = agent_tools {
                    grant.ensure_valid().map_err(|_| ControlError::Invalid)?;
                }
                ensure_external_mcp_servers(envelope, external_mcp_servers)?;
                envelope.ensure_valid().map_err(|_| ControlError::Invalid)
            }
            Self::Command {
                sequence,
                expires_at_unix_seconds,
                envelope,
                traceparent,
            } => {
                ensure_sequence(*sequence, *expires_at_unix_seconds)?;
                ensure_traceparent(traceparent.as_deref())?;
                envelope.ensure_valid().map_err(|_| ControlError::Invalid)
            }
            Self::Filesystem {
                sequence,
                expires_at_unix_seconds,
                request,
                traceparent,
            } => {
                ensure_sequence(*sequence, *expires_at_unix_seconds)?;
                ensure_traceparent(traceparent.as_deref())?;
                crate::ensure_filesystem_request(request)
            }
            Self::RevokeSessionCredentials {
                session_id,
                credential_ids,
            } => ensure_revoke_session_credentials(*session_id, credential_ids),
            Self::SessionNetworkDelta { session_id, rule } => {
                session_id
                    .ensure_valid()
                    .map_err(|_| ControlError::Invalid)?;
                rule.ensure_valid().map_err(|_| ControlError::Invalid)
            }
            Self::AcknowledgeEvents { .. } | Self::Drain => Ok(()),
        }
    }
}

/// A parent the server sent is a whole W3C `traceparent` or nothing.
fn ensure_traceparent(value: Option<&str>) -> Result<(), ControlError> {
    match value {
        Some(value) if gatehouse_trace_context::parse_parent(value).is_none() => {
            Err(ControlError::Invalid)
        }
        _ => Ok(()),
    }
}

fn ensure_sequence(sequence: u64, expires: u64) -> Result<(), ControlError> {
    if sequence == 0 || expires == 0 {
        return Err(ControlError::Invalid);
    }
    Ok(())
}

fn ensure_revoke_session_credentials(
    session_id: gatehouse_wire::SessionId,
    credential_ids: &[String],
) -> Result<(), ControlError> {
    session_id
        .ensure_valid()
        .map_err(|_| ControlError::Invalid)?;
    if credential_ids.len() > 128
        || credential_ids.iter().any(|id| {
            id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}

fn ensure_remote_assets(
    envelope: &StartSessionEnvelope,
    remote_assets: &[gatehouse_wire::RemoteAssetDescriptor],
) -> Result<(), ControlError> {
    if remote_assets.len() > 512 {
        return Err(ControlError::Invalid);
    }
    let mut total_bytes = 0_u64;
    for descriptor in remote_assets {
        descriptor
            .ensure_valid()
            .map_err(|_| ControlError::Invalid)?;
        total_bytes = total_bytes
            .checked_add(descriptor.size_bytes)
            .ok_or(ControlError::Invalid)?;
        if total_bytes > gatehouse_wire::MAX_ASSET_COLLECTION_BYTES as u64 {
            return Err(ControlError::Invalid);
        }
        if let Some(lease) = &descriptor.credential
            && (lease.purpose != gatehouse_wire::CredentialPurpose::AssetFetch
                || lease.environment_name != "ASSET_AUTH"
                || lease.recipient != descriptor.source_id
                || lease.actor_id != envelope.actor_id
                || lease.session_id != envelope.request.session_id
                || lease.profile_id != envelope.request.profile_id
                || lease.harness != envelope.request.harness)
        {
            return Err(ControlError::Invalid);
        }
    }
    Ok(())
}

fn ensure_start_network(
    envelope: &StartSessionEnvelope,
    network: Option<&gatehouse_wire::SessionNetworkConfig>,
) -> Result<(), ControlError> {
    match (&envelope.request.options.runtime.network, network) {
        (gatehouse_wire::NetworkAccess::Policy { id, revision }, Some(config)) => {
            config.ensure_valid().map_err(|_| ControlError::Invalid)?;
            let matches_policy = config.policy.id == *id && config.policy.revision == *revision;
            let matches_owner = config.grants.iter().all(|grant| {
                grant.owner_id == envelope.request.owner_id
                    && grant.session_id == envelope.request.session_id
            });
            if !matches_policy || !matches_owner {
                return Err(ControlError::Invalid);
            }
            Ok(())
        }
        (gatehouse_wire::NetworkAccess::Policy { .. }, None) | (_, Some(_)) => {
            Err(ControlError::Invalid)
        }
        (_, None) => Ok(()),
    }
}

fn ensure_external_mcp_servers(
    envelope: &StartSessionEnvelope,
    servers: &[gatehouse_wire::ExternalMcpLaunchDescriptor],
) -> Result<(), ControlError> {
    if servers.len() > gatehouse_wire::MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE {
        return Err(ControlError::Invalid);
    }
    let mut seen = BTreeSet::new();
    for server in servers {
        server.ensure_valid().map_err(|_| ControlError::Invalid)?;
        if !seen.insert(server.id.as_str()) {
            return Err(ControlError::Invalid);
        }
        let expected_recipient = format!("mcp:{}", server.id);
        for item in &server.env_leases {
            ensure_mcp_lease(envelope, &item.lease, &expected_recipient, &item.env_name)?;
        }
        for item in &server.header_leases {
            let expected_env = gatehouse_wire::mcp_header_env_name(&item.header_name);
            ensure_mcp_lease(envelope, &item.lease, &expected_recipient, &expected_env)?;
        }
    }
    Ok(())
}

fn ensure_mcp_lease(
    envelope: &StartSessionEnvelope,
    lease: &gatehouse_wire::CredentialLease,
    expected_recipient: &str,
    expected_env: &str,
) -> Result<(), ControlError> {
    if lease.purpose != gatehouse_wire::CredentialPurpose::McpServer
        || lease.recipient != expected_recipient
        || lease.environment_name != expected_env
        || lease.actor_id != envelope.actor_id
        || lease.session_id != envelope.request.session_id
        || lease.profile_id != envelope.request.profile_id
        || lease.harness != envelope.request.harness
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}
