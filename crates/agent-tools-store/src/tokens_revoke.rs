use std::collections::BTreeSet;

use mochiba_state::{Gatehouse, ServerError, service::change};

use crate::lineage::AgentToolLineage as _;
use crate::tokens::{SESSION_TOKENS_KIND, StoredAgentToolToken, TOKEN_KIND};
use gatehouse_wire::SessionId;

pub(crate) async fn revoke_session_and_descendants(
    server: &Gatehouse,
    session_id: SessionId,
) -> Result<(), ServerError> {
    let _guard = server.mutation.lock().await;
    let mut targets = vec![session_id];
    targets.extend(server.collect_descendants(session_id).await?);
    let mut changes = Vec::new();
    for target_id in targets {
        let Some(index_doc) = server
            .store
            .get(SESSION_TOKENS_KIND, &target_id.to_string())
            .await?
        else {
            continue;
        };
        let hashes: BTreeSet<String> =
            serde_json::from_value(index_doc.value).map_err(|_| ServerError::Unavailable)?;
        for hash in hashes {
            if let Some(tok_doc) = server.store.get(TOKEN_KIND, &hash).await? {
                let mut token: StoredAgentToolToken =
                    serde_json::from_value(tok_doc.value).map_err(|_| ServerError::Unavailable)?;
                if !token.revoked {
                    token.revoked = true;
                    changes.push(change(TOKEN_KIND, &hash, Some(tok_doc.revision), &token)?);
                }
            }
        }
    }
    for chunk in changes.chunks(50) {
        server.store.apply(chunk.to_vec()).await?;
    }
    Ok(())
}

pub(crate) async fn revoke_machine_tokens(
    server: &Gatehouse,
    machine_id: &str,
) -> Result<(), ServerError> {
    let _guard = server.mutation.lock().await;
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page(TOKEN_KIND, after.as_deref(), 100)
            .await?;
        let mut changes = Vec::new();
        for doc in page.documents {
            let mut token: StoredAgentToolToken =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if token.machine_id == machine_id && !token.revoked {
                token.revoked = true;
                changes.push(change(TOKEN_KIND, &doc.id, Some(doc.revision), &token)?);
            }
        }
        if !changes.is_empty() {
            server.store.apply(changes).await?;
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok(())
}
