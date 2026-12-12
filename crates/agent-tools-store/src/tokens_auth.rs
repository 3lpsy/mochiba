use gatehouse_wire::SessionId;
use mochiba_accounts::User;
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord,
    service::{digest, now},
};
use subtle::ConstantTimeEq;

use crate::lineage::{AgentToolLineage as _, is_terminal_status};
use crate::policy::AgentToolPolicyService as _;
use crate::tokens::{AgentToolContext, StoredAgentToolToken, TOKEN_KIND};

const MAX_RATE_LIMIT_SESSIONS: usize = 4_096;

pub(crate) async fn authenticate_token(
    server: &Gatehouse,
    secret: &str,
    expected_machine_id: Option<&str>,
) -> Result<AgentToolContext, ServerError> {
    if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ServerError::Unauthenticated);
    }
    let computed_hash = digest(secret.as_bytes());
    let Some(doc) = server.store.get(TOKEN_KIND, &computed_hash).await? else {
        return Err(ServerError::Unauthenticated);
    };
    let token: StoredAgentToolToken =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    if !bool::from(token.hash.as_bytes().ct_eq(computed_hash.as_bytes())) {
        return Err(ServerError::Unauthenticated);
    }
    let current = now();
    if token.revoked || current >= token.expires_at {
        return Err(ServerError::Unauthenticated);
    }
    if expected_machine_id.is_some_and(|expected| expected != token.machine_id) {
        return Err(ServerError::Forbidden);
    }
    ensure_session_and_ancestors_live(server, token.session_id).await?;
    let (_, session): (_, SessionRecord) = server
        .document("sessions", &token.session_id.to_string())
        .await
        .map_err(|_| ServerError::Unauthenticated)?;
    if session.machine_id != token.machine_id || session.owner_id != token.owner_id {
        return Err(ServerError::Forbidden);
    }
    let (_, user): (_, User) = server
        .document("users", &token.owner_id.to_string())
        .await
        .map_err(|_| ServerError::Unauthenticated)?;
    if !user.enabled
        || user.auth_epoch != token.auth_epoch
        || session
            .owner_auth_epoch
            .is_some_and(|epoch| epoch != user.auth_epoch)
    {
        return Err(ServerError::Unauthenticated);
    }
    let (_, machine): (_, Machine) = server
        .document("machines", &token.machine_id)
        .await
        .map_err(|_| ServerError::Unauthenticated)?;
    if machine.is_revoked {
        return Err(ServerError::Forbidden);
    }
    let (_, _, effective_policy) = server.effective_agent_tool_policy(token.session_id).await?;
    if !effective_policy.enabled {
        return Err(ServerError::Forbidden);
    }
    Ok(AgentToolContext {
        session_id: token.session_id,
        actor_id: token.owner_id,
        owner_principal: user.principal,
        auth_epoch: token.auth_epoch,
        profile_id: token.profile_id,
        machine_id: token.machine_id,
        effective_policy,
        token_hash: computed_hash,
        token_expires_at: token.expires_at,
    })
}

/// Verifies `session_id` and every ancestor in `agent_tool_lineage` are active and not ending.
pub(crate) async fn ensure_session_and_ancestors_live(
    server: &Gatehouse,
    session_id: SessionId,
) -> Result<(), ServerError> {
    let mut chain = vec![session_id];
    chain.extend(server.collect_ancestors(session_id).await?);
    for id in chain {
        let Some(doc) = server.store.get("sessions", &id.to_string()).await? else {
            return Err(ServerError::Forbidden);
        };
        let record: SessionRecord =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if is_terminal_status(&record.status) || record.revocation_pending {
            return Err(ServerError::Forbidden);
        }
        let root = conversation_root(server, id).await?;
        if server
            .store
            .get("session_endings", &root.to_string())
            .await?
            .is_some()
        {
            return Err(ServerError::Forbidden);
        }
    }
    Ok(())
}

async fn conversation_root(
    server: &Gatehouse,
    session_id: SessionId,
) -> Result<SessionId, ServerError> {
    if let Some(doc) = server
        .store
        .get("session_conversations", &session_id.to_string())
        .await?
    {
        let root: SessionId =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        return Ok(root);
    }
    Ok(session_id)
}

pub(crate) async fn check_rate_limit(
    server: &Gatehouse,
    session_id: SessionId,
    max_per_minute: u16,
) -> Result<(), ServerError> {
    let current = now();
    let cutoff = current.saturating_sub(60);
    let mut map = server.agent_tool_rate_limits.lock().await;
    if map.len() > MAX_RATE_LIMIT_SESSIONS {
        map.retain(|_, window| window.back().is_some_and(|&ts| ts > cutoff));
    }
    let window = map.entry(session_id).or_default();
    while window.front().is_some_and(|&ts| ts <= cutoff) {
        window.pop_front();
    }
    if window.len() >= usize::from(max_per_minute) {
        return Err(ServerError::Conflict);
    }
    window.push_back(current);
    Ok(())
}
