use std::collections::{BTreeMap, BTreeSet};

use gatehouse_store::{Change, StoreError};
use gatehouse_wire::{CrossSessionAccessGrant, SessionId};
use mochiba_state::{
    Gatehouse, ServerError,
    service::{change, now},
};

use crate::grants::GRANTS_KIND;
use crate::tokens::{
    REDEEM_GRANT_KIND, RedeemGrantRecord, SESSION_TOKENS_KIND, StoredAgentToolToken, TOKEN_KIND,
};

pub const PENDING_SPAWNS_KIND: &str = "agent_tool_pending_spawns";

pub(crate) async fn sweep_tokens(server: &Gatehouse) -> Result<usize, ServerError> {
    let current = now();
    let mut removed = sweep_expired_tokens(server, current).await?;
    removed += sweep_redeem_grants(server, current).await?;
    removed += sweep_inactive_grants(server, current).await?;
    removed += sweep_finished_pending_spawns(server).await?;

    let cutoff = current.saturating_sub(60);
    let mut rate_limits = server.agent_tool_rate_limits.lock().await;
    rate_limits.retain(|_, window| window.back().is_some_and(|&ts| ts > cutoff));
    Ok(removed)
}

async fn sweep_expired_tokens(server: &Gatehouse, current: u64) -> Result<usize, ServerError> {
    let mut removed = 0_usize;
    let mut after = None;
    let mut pruned_by_session: BTreeMap<SessionId, BTreeSet<String>> = BTreeMap::new();
    loop {
        let _guard = server.mutation.lock().await;
        let page = server
            .store
            .list_page(TOKEN_KIND, after.as_deref(), 100)
            .await?;
        let mut changes = Vec::new();
        for doc in page.documents {
            let token: StoredAgentToolToken =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if token.revoked || current >= token.expires_at {
                pruned_by_session
                    .entry(token.session_id)
                    .or_default()
                    .insert(doc.id.clone());
                changes.push(delete_change(TOKEN_KIND, doc.id, doc.revision));
            }
        }
        removed += apply_ignore_conflict(server, changes).await?;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    prune_session_token_indices(server, pruned_by_session).await?;
    let _ = server.store.purge_deleted(TOKEN_KIND, 500).await;
    let _ = server.store.purge_deleted(SESSION_TOKENS_KIND, 500).await;
    Ok(removed)
}

async fn prune_session_token_indices(
    server: &Gatehouse,
    pruned: BTreeMap<SessionId, BTreeSet<String>>,
) -> Result<(), ServerError> {
    if pruned.is_empty() {
        return Ok(());
    }
    let _guard = server.mutation.lock().await;
    let mut changes = Vec::new();
    for (session_id, dead_hashes) in pruned {
        let key = session_id.to_string();
        let Some(doc) = server.store.get(SESSION_TOKENS_KIND, &key).await? else {
            continue;
        };
        let mut hashes: BTreeSet<String> =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        let before = hashes.len();
        hashes.retain(|h| !dead_hashes.contains(h));
        if hashes.len() == before {
            continue;
        }
        if hashes.is_empty() {
            changes.push(delete_change(SESSION_TOKENS_KIND, key, doc.revision));
        } else {
            changes.push(change(
                SESSION_TOKENS_KIND,
                &key,
                Some(doc.revision),
                &hashes,
            )?);
        }
    }
    for chunk in changes.chunks(50) {
        let _ = apply_ignore_conflict(server, chunk.to_vec()).await?;
    }
    Ok(())
}

async fn sweep_redeem_grants(server: &Gatehouse, current: u64) -> Result<usize, ServerError> {
    let mut removed = 0_usize;
    let mut after = None;
    loop {
        let _guard = server.mutation.lock().await;
        let page = server
            .store
            .list_page(REDEEM_GRANT_KIND, after.as_deref(), 100)
            .await?;
        let mut changes = Vec::new();
        for doc in page.documents {
            let grant: RedeemGrantRecord =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if grant.redeemed || current >= grant.expires_at {
                changes.push(delete_change(REDEEM_GRANT_KIND, doc.id, doc.revision));
            }
        }
        removed += apply_ignore_conflict(server, changes).await?;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    let _ = server.store.purge_deleted(REDEEM_GRANT_KIND, 500).await;
    Ok(removed)
}

async fn sweep_inactive_grants(server: &Gatehouse, current: u64) -> Result<usize, ServerError> {
    let mut removed = 0_usize;
    let mut after = None;
    loop {
        let _guard = server.mutation.lock().await;
        let page = server
            .store
            .list_page(GRANTS_KIND, after.as_deref(), 100)
            .await?;
        let mut changes = Vec::new();
        for doc in page.documents {
            let grant: CrossSessionAccessGrant =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if !grant.is_active(current) {
                changes.push(delete_change(GRANTS_KIND, doc.id, doc.revision));
            }
        }
        removed += apply_ignore_conflict(server, changes).await?;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    let _ = server.store.purge_deleted(GRANTS_KIND, 500).await;
    Ok(removed)
}

async fn sweep_finished_pending_spawns(server: &Gatehouse) -> Result<usize, ServerError> {
    let mut removed = 0_usize;
    let mut after = None;
    loop {
        let _guard = server.mutation.lock().await;
        let page = server
            .store
            .list_page(PENDING_SPAWNS_KIND, after.as_deref(), 100)
            .await?;
        let mut changes = Vec::new();
        for doc in page.documents {
            let status = doc.value.get("status").and_then(serde_json::Value::as_str);
            if status != Some("provisioning") {
                changes.push(delete_change(PENDING_SPAWNS_KIND, doc.id, doc.revision));
            }
        }
        removed += apply_ignore_conflict(server, changes).await?;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    let _ = server.store.purge_deleted(PENDING_SPAWNS_KIND, 500).await;
    Ok(removed)
}

fn delete_change(kind: &str, id: String, revision: u64) -> Change {
    Change {
        kind: kind.into(),
        id,
        expected_revision: Some(revision),
        value: None,
    }
}

async fn apply_ignore_conflict(
    server: &Gatehouse,
    changes: Vec<Change>,
) -> Result<usize, ServerError> {
    if changes.is_empty() {
        return Ok(0);
    }
    let count = changes.len();
    match server.store.apply(changes).await {
        Ok(_) => Ok(count),
        Err(StoreError::Conflict) => Ok(0),
        Err(err) => Err(err.into()),
    }
}
