use gatehouse_vault::{Access, VaultError};
use gatehouse_wire::{
    CredentialPurpose, EnsureValid, ExternalMcpServer, MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE,
    is_valid_mcp_server_id, mcp_header_env_name,
};

use crate::{Gatehouse, Principal, Profile, ServerError};

pub const MCP_SERVERS_KIND: &str = "mcp_servers";

/// Validates Vault credential references on an external MCP server against purpose, recipient, and env scopes.
pub async fn ensure_mcp_server_bindings(
    server: &Gatehouse,
    actor: &Principal,
    mcp: &ExternalMcpServer,
) -> Result<(), ServerError> {
    mcp.ensure_valid().map_err(|_| ServerError::Invalid)?;
    if mcp.env_credentials.is_empty() && mcp.header_credentials.is_empty() {
        return Ok(());
    }
    let vault = server.vault()?;
    let access = Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    };
    let expected_recipient = format!("mcp:{}", mcp.id);
    for binding in &mcp.env_credentials {
        ensure_credential_binding(
            vault,
            access,
            &binding.credential_id,
            &expected_recipient,
            &binding.env_name,
        )
        .await?;
    }
    for binding in &mcp.header_credentials {
        let env_name = mcp_header_env_name(&binding.header_name);
        ensure_credential_binding(
            vault,
            access,
            &binding.credential_id,
            &expected_recipient,
            &env_name,
        )
        .await?;
    }
    Ok(())
}

async fn ensure_credential_binding(
    vault: &gatehouse_vault::Vault,
    access: Access,
    credential_id: &str,
    expected_recipient: &str,
    expected_env_name: &str,
) -> Result<(), ServerError> {
    let record = vault
        .get(access, credential_id)
        .await
        .map_err(|error| match error {
            VaultError::Missing | VaultError::Invalid(_) => ServerError::Invalid,
            VaultError::Denied => ServerError::Forbidden,
            _ => ServerError::Unavailable,
        })?;
    let meta = &record.metadata;
    let has_delivery = meta.allowed_deliveries.iter().any(|delivery| {
        delivery.purpose == CredentialPurpose::McpServer && delivery.recipient == expected_recipient
    });
    let has_env = meta
        .allowed_environment_names
        .iter()
        .any(|name| name == expected_env_name);
    if !meta.is_active || meta.ai.is_some() || meta.git.is_some() || !has_delivery || !has_env {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

/// Ensures every external MCP server referenced by a profile is a valid slug and exists in the catalog.
pub(super) async fn ensure_profile_mcp_server_refs(
    server: &Gatehouse,
    profile: &Profile,
) -> Result<(), ServerError> {
    if profile.allowed_mcp_server_ids.len() > MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE {
        return Err(ServerError::Invalid);
    }
    for id in &profile.allowed_mcp_server_ids {
        if !is_valid_mcp_server_id(id) {
            return Err(ServerError::Invalid);
        }
        if server.store.get(MCP_SERVERS_KIND, id).await?.is_none() {
            return Err(ServerError::Invalid);
        }
    }
    Ok(())
}
