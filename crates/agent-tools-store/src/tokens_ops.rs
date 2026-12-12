use std::collections::BTreeSet;

use gatehouse_store::Change;
use gatehouse_wire::{AgentToolTokenRefreshResponse, RequestId, SessionId};
use mochiba_accounts::User;
use mochiba_state::{
    Gatehouse, Machine, ServerError, SessionRecord,
    service::{change, digest, now},
};

use crate::lineage::is_terminal_status;
use crate::policy::AgentToolPolicyService as _;
use crate::tokens::{
    AgentToolContext, REDEEM_GRANT_KIND, REFRESH_OVERLAP_GRACE_SECONDS, RedeemGrantRecord,
    SESSION_TOKENS_KIND, StoredAgentToolToken, TOKEN_KIND,
};
use crate::tokens_auth::ensure_session_and_ancestors_live;

pub(crate) async fn redeem_tool_token(
    server: &Gatehouse,
    machine_id: &str,
    grant_id: RequestId,
) -> Result<AgentToolTokenRefreshResponse, ServerError> {
    let _guard = server.mutation.lock().await;
    let (doc, mut grant): (_, RedeemGrantRecord) = server
        .document(REDEEM_GRANT_KIND, &grant_id.to_string())
        .await
        .map_err(|_| ServerError::Unauthenticated)?;
    let current = now();
    if grant.redeemed || current >= grant.expires_at || grant.machine_id != machine_id {
        return Err(ServerError::Unauthenticated);
    }
    let (_, session): (_, SessionRecord) = server
        .document("sessions", &grant.session_id.to_string())
        .await?;
    if session.machine_id != machine_id
        || session.start.request.profile_id != grant.profile_id
        || is_terminal_status(&session.status)
        || session.revocation_pending
    {
        return Err(ServerError::Forbidden);
    }
    ensure_session_and_ancestors_live(server, grant.session_id).await?;
    let (_, user): (_, User) = server
        .document("users", &grant.owner_id.to_string())
        .await?;
    if !user.enabled
        || user.auth_epoch != grant.auth_epoch
        || session
            .owner_auth_epoch
            .is_some_and(|epoch| epoch != user.auth_epoch)
    {
        return Err(ServerError::Forbidden);
    }
    let (_, machine): (_, Machine) = server.document("machines", machine_id).await?;
    if machine.is_revoked {
        return Err(ServerError::Forbidden);
    }
    let (_, _, effective) = server.effective_agent_tool_policy(grant.session_id).await?;
    if !effective.enabled {
        return Err(ServerError::Forbidden);
    }
    grant.redeemed = true;
    let redeem_change = change(
        REDEEM_GRANT_KIND,
        &grant_id.to_string(),
        Some(doc.revision),
        &grant,
    )?;
    mint_token(
        server,
        &session,
        user.auth_epoch,
        effective.limits.tool_token_ttl_seconds,
        vec![redeem_change],
        None,
    )
    .await
}

pub(crate) async fn refresh_tool_token_mtls(
    server: &Gatehouse,
    machine_id: &str,
    session_id: SessionId,
) -> Result<AgentToolTokenRefreshResponse, ServerError> {
    let _guard = server.mutation.lock().await;
    let (_, session): (_, SessionRecord) =
        server.document("sessions", &session_id.to_string()).await?;
    if session.machine_id != machine_id {
        return Err(ServerError::Forbidden);
    }
    ensure_session_and_ancestors_live(server, session_id).await?;
    let (_, user): (_, User) = server
        .document("users", &session.owner_id.to_string())
        .await?;
    // Require the user's current auth_epoch to match the epoch recorded at session admission.
    let expected_epoch = session.owner_auth_epoch.ok_or(ServerError::Forbidden)?;
    if !user.enabled || user.auth_epoch != expected_epoch {
        return Err(ServerError::Forbidden);
    }
    let (_, machine): (_, Machine) = server.document("machines", machine_id).await?;
    if machine.is_revoked {
        return Err(ServerError::Forbidden);
    }
    let (_, _, effective) = server.effective_agent_tool_policy(session_id).await?;
    if !effective.enabled {
        return Err(ServerError::Forbidden);
    }
    mint_token(
        server,
        &session,
        user.auth_epoch,
        effective.limits.tool_token_ttl_seconds,
        Vec::new(),
        None,
    )
    .await
}

pub(crate) async fn refresh_tool_token_bearer(
    server: &Gatehouse,
    current: &AgentToolContext,
) -> Result<AgentToolTokenRefreshResponse, ServerError> {
    let _guard = server.mutation.lock().await;
    ensure_session_and_ancestors_live(server, current.session_id).await?;
    let (_, session): (_, SessionRecord) = server
        .document("sessions", &current.session_id.to_string())
        .await?;
    let (_, user): (_, User) = server
        .document("users", &session.owner_id.to_string())
        .await?;
    if !user.enabled
        || user.auth_epoch != current.auth_epoch
        || session
            .owner_auth_epoch
            .is_some_and(|epoch| epoch != user.auth_epoch)
    {
        return Err(ServerError::Forbidden);
    }
    let (_, machine): (_, Machine) = server.document("machines", &session.machine_id).await?;
    if machine.is_revoked {
        return Err(ServerError::Forbidden);
    }
    let (_, _, effective) = server
        .effective_agent_tool_policy(current.session_id)
        .await?;
    if !effective.enabled {
        return Err(ServerError::Forbidden);
    }
    mint_token(
        server,
        &session,
        user.auth_epoch,
        effective.limits.tool_token_ttl_seconds,
        Vec::new(),
        Some(&current.token_hash),
    )
    .await
}

async fn mint_token(
    server: &Gatehouse,
    session: &SessionRecord,
    auth_epoch: u64,
    ttl_seconds: u64,
    mut changes: Vec<Change>,
    overlap_hash: Option<&str>,
) -> Result<AgentToolTokenRefreshResponse, ServerError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| ServerError::Unavailable)?;
    let secret = hex::encode(raw);
    let hash = digest(secret.as_bytes());
    let current = now();
    let expires_at = current.saturating_add(ttl_seconds);
    let stored = StoredAgentToolToken {
        hash: hash.clone(),
        session_id: session.id,
        owner_id: session.owner_id,
        profile_id: session.start.request.profile_id,
        machine_id: session.machine_id.clone(),
        auth_epoch,
        expires_at,
        revoked: false,
    };
    changes.push(change(TOKEN_KIND, &hash, None, &stored)?);
    let existing_index = server
        .store
        .get(SESSION_TOKENS_KIND, &session.id.to_string())
        .await?;
    let mut hashes: BTreeSet<String> = existing_index
        .as_ref()
        .map(|doc| serde_json::from_value(doc.value.clone()))
        .transpose()
        .map_err(|_| ServerError::Unavailable)?
        .unwrap_or_default();
    hashes.insert(hash);
    changes.push(change(
        SESSION_TOKENS_KIND,
        &session.id.to_string(),
        existing_index.map(|doc| doc.revision),
        &hashes,
    )?);
    if let Some(old_hash) = overlap_hash
        && let Some(old_doc) = server.store.get(TOKEN_KIND, old_hash).await?
    {
        let mut old: StoredAgentToolToken =
            serde_json::from_value(old_doc.value).map_err(|_| ServerError::Unavailable)?;
        let grace_expiry = current.saturating_add(REFRESH_OVERLAP_GRACE_SECONDS);
        if old.expires_at > grace_expiry {
            old.expires_at = grace_expiry;
            changes.push(change(TOKEN_KIND, old_hash, Some(old_doc.revision), &old)?);
        }
    }
    server.store.apply(changes).await?;
    Ok(AgentToolTokenRefreshResponse {
        token: secret,
        expires_at_unix_seconds: expires_at,
    })
}
