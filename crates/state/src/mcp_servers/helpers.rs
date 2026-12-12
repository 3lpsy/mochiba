use std::collections::BTreeSet;

use gatehouse_wire::{CredentialAuditAction, ExternalMcpServer};

use crate::{Gatehouse, Principal, Profile, ServerError};

/// Returns whether a proposed update widens tool access compared to `prior`.
pub(super) fn is_tool_filter_widened(prior: &ExternalMcpServer, next: &ExternalMcpServer) -> bool {
    if !prior.allowed_tools.is_empty() {
        if next.allowed_tools.is_empty() {
            return true;
        }
        let prior_allowed: BTreeSet<&str> =
            prior.allowed_tools.iter().map(String::as_str).collect();
        if next
            .allowed_tools
            .iter()
            .any(|tool| !prior_allowed.contains(tool.as_str()))
        {
            return true;
        }
    }
    let next_denied: BTreeSet<&str> = next.denied_tools.iter().map(String::as_str).collect();
    prior
        .denied_tools
        .iter()
        .any(|tool| !next_denied.contains(tool.as_str()))
}

pub(super) fn is_visible(
    actor: &Principal,
    permitted_ids: Option<&BTreeSet<String>>,
    server: &ExternalMcpServer,
) -> bool {
    if actor.is_admin {
        return true;
    }
    server.enabled
        && server.approved
        && permitted_ids.is_some_and(|allowed| allowed.contains(&server.id))
}

pub(super) async fn allowed_mcp_ids_for_actor(
    server: &Gatehouse,
    actor: &Principal,
) -> Result<BTreeSet<String>, ServerError> {
    let mut allowed = BTreeSet::new();
    for profile_id in &actor.profiles {
        let Some(doc) = server
            .store
            .get("profiles", &profile_id.to_string())
            .await?
        else {
            continue;
        };
        let profile: Profile =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if profile.enabled {
            allowed.extend(profile.allowed_mcp_server_ids);
        }
    }
    Ok(allowed)
}

pub(super) async fn is_referenced_by_any_profile(
    server: &Gatehouse,
    id: &str,
) -> Result<bool, ServerError> {
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("profiles", after.as_deref(), 200)
            .await?;
        for document in page.documents {
            let profile: Profile =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if profile.allowed_mcp_server_ids.contains(id) {
                return Ok(true);
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok(false)
}

pub(super) fn saved_audit_detail(server: &ExternalMcpServer) -> String {
    format!(
        "transport={} enabled={} approved={} env_bindings={} header_bindings={}",
        server.transport.kind_name(),
        server.enabled,
        server.approved,
        server.env_credentials.len(),
        server.header_credentials.len()
    )
}

pub(super) async fn record_audit_best_effort(
    server: &Gatehouse,
    actor: &Principal,
    action: CredentialAuditAction,
    server_id: &str,
    detail: &str,
) {
    if let Ok(vault) = server.vault() {
        let _ = vault
            .record_mcp_audit(actor.actor_id, action, server_id, None, detail)
            .await;
    }
}
