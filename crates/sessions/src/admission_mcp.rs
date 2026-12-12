use std::collections::BTreeMap;

use gatehouse_vault::LeaseRequest;
use gatehouse_wire::{
    CredentialAuditAction, CredentialLease, CredentialPurpose, EnsureValid, ExternalMcpEnvLease,
    ExternalMcpHeaderLease, ExternalMcpLaunchDescriptor, ExternalMcpServer, NetworkAccess,
    SessionId, StartSessionEnvelope, mcp_header_env_name,
};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, mcp_servers::MCP_SERVERS_KIND};

const EXTERNAL_MCP_LEASE_TTL_SECONDS: u64 = 300;

/// Resolves allowlisted external MCP servers and their pre-lease credential requests (fail closed).
pub(super) async fn resolve_external_mcp_plan(
    server: &Gatehouse,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
) -> Result<(Vec<ExternalMcpServer>, Vec<LeaseRequest>), ServerError> {
    if profile.allowed_mcp_server_ids.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let session_id = envelope.request.session_id;
    let is_network_locked = matches!(
        envelope.request.options.runtime.network,
        NetworkAccess::Disabled | NetworkAccess::Loopback
    );
    let mut servers = Vec::with_capacity(profile.allowed_mcp_server_ids.len());
    let mut requests = Vec::new();
    for id in &profile.allowed_mcp_server_ids {
        let Some(doc) = server.store.get(MCP_SERVERS_KIND, id).await? else {
            return Err(ServerError::Forbidden);
        };
        let mcp: ExternalMcpServer =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if !mcp.enabled || !mcp.approved {
            return Err(ServerError::Forbidden);
        }
        mcp.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if mcp.transport.is_network() && is_network_locked {
            return Err(ServerError::Forbidden);
        }
        let recipient = format!("mcp:{}", mcp.id);
        for binding in &mcp.env_credentials {
            requests.push(LeaseRequest {
                credential_id: binding.credential_id.clone(),
                session_id,
                environment_name: binding.env_name.clone(),
                purpose: CredentialPurpose::McpServer,
                recipient: recipient.clone(),
                ttl_seconds: EXTERNAL_MCP_LEASE_TTL_SECONDS,
            });
        }
        for binding in &mcp.header_credentials {
            requests.push(LeaseRequest {
                credential_id: binding.credential_id.clone(),
                session_id,
                environment_name: mcp_header_env_name(&binding.header_name),
                purpose: CredentialPurpose::McpServer,
                recipient: recipient.clone(),
                ttl_seconds: EXTERNAL_MCP_LEASE_TTL_SECONDS,
            });
        }
        servers.push(mcp);
    }
    Ok((servers, requests))
}

/// Re-verifies persisted external MCP snapshots against live catalog approval/enabled state on preparing retry.
pub(super) async fn ensure_persisted_external_mcp_still_approved(
    server: &Gatehouse,
    servers: &[ExternalMcpServer],
) -> Result<(), ServerError> {
    for snapshot in servers {
        let Some(doc) = server.store.get(MCP_SERVERS_KIND, &snapshot.id).await? else {
            return Err(ServerError::Forbidden);
        };
        let live: ExternalMcpServer =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if !live.enabled || !live.approved || live != *snapshot {
            return Err(ServerError::Forbidden);
        }
        live.ensure_valid().map_err(|_| ServerError::Invalid)?;
    }
    Ok(())
}

/// Pairs frozen external MCP snapshots with minted leases and records metadata-only injection audit.
pub(super) async fn assemble_external_mcp_descriptors(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    servers: Vec<ExternalMcpServer>,
    leases: Vec<CredentialLease>,
) -> Result<Vec<ExternalMcpLaunchDescriptor>, ServerError> {
    if servers.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_key: BTreeMap<(String, String), CredentialLease> = leases
        .into_iter()
        .map(|lease| {
            (
                (lease.recipient.clone(), lease.environment_name.clone()),
                lease,
            )
        })
        .collect();
    let mut descriptors = Vec::with_capacity(servers.len());
    for mcp in servers {
        let recipient = format!("mcp:{}", mcp.id);
        let mut env_leases = Vec::with_capacity(mcp.env_credentials.len());
        let mut cred_ids = Vec::new();
        for binding in &mcp.env_credentials {
            let lease = by_key
                .remove(&(recipient.clone(), binding.env_name.clone()))
                .ok_or(ServerError::Unavailable)?;
            cred_ids.push(binding.credential_id.clone());
            env_leases.push(ExternalMcpEnvLease {
                env_name: binding.env_name.clone(),
                lease,
            });
        }
        let mut header_leases = Vec::with_capacity(mcp.header_credentials.len());
        for binding in &mcp.header_credentials {
            let env_name = mcp_header_env_name(&binding.header_name);
            let lease = by_key
                .remove(&(recipient.clone(), env_name))
                .ok_or(ServerError::Unavailable)?;
            cred_ids.push(binding.credential_id.clone());
            header_leases.push(ExternalMcpHeaderLease {
                header_name: binding.header_name.clone(),
                value_prefix: binding.value_prefix.clone(),
                lease,
            });
        }
        let detail = format!(
            "transport={} credentials={}",
            mcp.transport.kind_name(),
            if cred_ids.is_empty() {
                "none".to_owned()
            } else {
                cred_ids.join(",")
            }
        );
        if let Ok(vault) = server.vault() {
            let _ = vault
                .record_mcp_audit(
                    actor.actor_id,
                    CredentialAuditAction::McpServerInjected,
                    &mcp.id,
                    Some(session_id),
                    &detail,
                )
                .await;
        }
        let descriptor = ExternalMcpLaunchDescriptor {
            id: mcp.id,
            transport: mcp.transport,
            env_leases,
            header_leases,
            allowed_tools: mcp.allowed_tools,
            denied_tools: mcp.denied_tools,
            timeout_seconds: mcp.timeout_seconds,
        };
        descriptor
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        descriptors.push(descriptor);
    }
    Ok(descriptors)
}
