use std::collections::{BTreeSet, VecDeque};

use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, EnsureValid, MAX_SPAWN_DEPTH_CEILING, SessionId, SessionSpawnLineage,
};
use mochiba_state::{Gatehouse, ServerError, SessionRecord, service::change};
use uuid::Uuid;

use crate::lineage::{LINEAGE_KIND, is_terminal_status};
use crate::sweep::PENDING_SPAWNS_KIND;

pub(crate) async fn rollback_child_spawn_inner(
    server: &Gatehouse,
    parent_id: SessionId,
    child_id: SessionId,
) -> Result<(), ServerError> {
    let _guard = server.mutation.lock().await;
    let mut changes = Vec::new();
    if let Some(parent_doc) = server
        .store
        .get(LINEAGE_KIND, &parent_id.to_string())
        .await?
    {
        let mut parent: SessionSpawnLineage =
            serde_json::from_value(parent_doc.value).map_err(|_| ServerError::Unavailable)?;
        let before = parent.child_session_ids.len();
        parent.child_session_ids.retain(|id| *id != child_id);
        if parent.child_session_ids.len() < before {
            parent.total_spawns = parent.total_spawns.saturating_sub(1);
            changes.push(change(
                LINEAGE_KIND,
                &parent_id.to_string(),
                Some(parent_doc.revision),
                &parent,
            )?);
        }
    }
    if let Some(child_doc) = server
        .store
        .get(LINEAGE_KIND, &child_id.to_string())
        .await?
    {
        changes.push(Change {
            kind: LINEAGE_KIND.into(),
            id: child_id.to_string(),
            expected_revision: Some(child_doc.revision),
            value: None,
        });
    }
    if !changes.is_empty() {
        server.store.apply(changes).await?;
    }
    Ok(())
}

pub(crate) async fn commit_child_lineage(
    server: &Gatehouse,
    mut parent: SessionSpawnLineage,
    parent_revision: Option<u64>,
    child_id: SessionId,
    max_depth: u8,
    worker_lease_id: Option<Uuid>,
    template_id: Option<String>,
) -> Result<SessionSpawnLineage, ServerError> {
    let child_depth = parent
        .spawn_depth
        .checked_add(1)
        .ok_or(ServerError::Conflict)?;
    if child_depth > MAX_SPAWN_DEPTH_CEILING {
        return Err(ServerError::Forbidden);
    }
    let inherited_max = max_depth.min(MAX_SPAWN_DEPTH_CEILING);
    parent.total_spawns = parent
        .total_spawns
        .checked_add(1)
        .ok_or(ServerError::Conflict)?;
    if !parent.child_session_ids.contains(&child_id) {
        parent.child_session_ids.push(child_id);
    }
    let child = SessionSpawnLineage {
        session_id: child_id,
        parent_session_id: Some(parent.session_id),
        root_session_id: parent.root_session_id,
        spawn_depth: child_depth,
        inherited_max_spawn_depth: inherited_max,
        total_spawns: 0,
        child_session_ids: Vec::new(),
        worker_lease_id,
        template_id,
    };
    parent.ensure_valid().map_err(|_| ServerError::Invalid)?;
    child.ensure_valid().map_err(|_| ServerError::Invalid)?;
    server
        .store
        .apply(vec![
            change(
                LINEAGE_KIND,
                &parent.session_id.to_string(),
                parent_revision,
                &parent,
            )?,
            change(LINEAGE_KIND, &child_id.to_string(), None, &child)?,
        ])
        .await?;
    Ok(child)
}

pub(crate) async fn collect_ancestors_inner(
    server: &Gatehouse,
    session_id: SessionId,
) -> Result<Vec<SessionId>, ServerError> {
    let mut ancestors = Vec::new();
    let mut visited = BTreeSet::from([session_id]);
    let mut current = session_id;
    for _ in 0..=MAX_SPAWN_DEPTH_CEILING {
        let Some(doc) = server.store.get(LINEAGE_KIND, &current.to_string()).await? else {
            break;
        };
        let lineage: SessionSpawnLineage =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        let Some(parent) = lineage.parent_session_id else {
            break;
        };
        if !visited.insert(parent) {
            break;
        }
        ancestors.push(parent);
        current = parent;
    }
    Ok(ancestors)
}

pub(crate) async fn collect_descendants_inner(
    server: &Gatehouse,
    session_id: SessionId,
) -> Result<Vec<SessionId>, ServerError> {
    let mut descendants = Vec::new();
    let mut visited = BTreeSet::from([session_id]);
    let mut queue = VecDeque::from([(session_id, 0_u8)]);
    while let Some((current, depth)) = queue.pop_front() {
        if depth >= MAX_SPAWN_DEPTH_CEILING {
            continue;
        }
        let Some(doc) = server.store.get(LINEAGE_KIND, &current.to_string()).await? else {
            continue;
        };
        let lineage: SessionSpawnLineage =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        for child in lineage.child_session_ids {
            if visited.insert(child) {
                descendants.push(child);
                queue.push_back((child, depth + 1));
            }
        }
    }
    Ok(descendants)
}

pub(crate) async fn count_active_children_inner(
    server: &Gatehouse,
    parent_id: SessionId,
) -> Result<u16, ServerError> {
    let Some(doc) = server
        .store
        .get(LINEAGE_KIND, &parent_id.to_string())
        .await?
    else {
        return Ok(0);
    };
    let lineage: SessionSpawnLineage =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    let mut active = 0_u16;
    for child_id in lineage.child_session_ids {
        if let Some(row) = server.store.get("sessions", &child_id.to_string()).await? {
            let record: SessionRecord =
                serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
            if !is_terminal_status(&record.status) {
                active = active.saturating_add(1);
            }
        } else if server
            .store
            .get(LINEAGE_KIND, &child_id.to_string())
            .await?
            .is_some()
        {
            // Reserved child or provisioning JIT spawn counts toward active_children.
            active = active.saturating_add(1);
        }
    }
    Ok(active)
}

pub(crate) async fn count_owner_active_spawned_inner(
    server: &Gatehouse,
    owner_id: ActorId,
) -> Result<usize, ServerError> {
    let mut seen_sessions = BTreeSet::new();
    let mut count = 0_usize;
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("sessions", after.as_deref(), 200)
            .await?;
        for doc in page.documents {
            let record: SessionRecord =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            seen_sessions.insert(record.id);
            if record.owner_id == owner_id
                && record.spawned_by_agent
                && !is_terminal_status(&record.status)
            {
                count = count.saturating_add(1);
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    // Count in-flight reserved children in lineage not yet written to `sessions`.
    let mut lineage_after = None;
    loop {
        let page = server
            .store
            .list_page(LINEAGE_KIND, lineage_after.as_deref(), 200)
            .await?;
        for doc in page.documents {
            let lineage: SessionSpawnLineage =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if lineage.parent_session_id.is_some()
                && !seen_sessions.contains(&lineage.session_id)
                && let Some(root_doc) = server
                    .store
                    .get("sessions", &lineage.root_session_id.to_string())
                    .await?
            {
                let root: SessionRecord =
                    serde_json::from_value(root_doc.value).map_err(|_| ServerError::Unavailable)?;
                if root.owner_id == owner_id && seen_sessions.insert(lineage.session_id) {
                    count = count.saturating_add(1);
                }
            }
        }
        lineage_after = page.next;
        if lineage_after.is_none() {
            break;
        }
    }
    // Count provisioning JIT spawns not yet in `sessions` or `lineage`.
    let mut pending_after = None;
    loop {
        let page = server
            .store
            .list_page(PENDING_SPAWNS_KIND, pending_after.as_deref(), 200)
            .await?;
        for doc in page.documents {
            let status = doc.value.get("status").and_then(serde_json::Value::as_str);
            let pending_owner = doc
                .value
                .get("owner_id")
                .and_then(|v| serde_json::from_value::<ActorId>(v.clone()).ok());
            let child_id = doc
                .value
                .get("child_id")
                .and_then(|v| serde_json::from_value::<SessionId>(v.clone()).ok());
            if status == Some("provisioning")
                && pending_owner == Some(owner_id)
                && child_id.is_some_and(|id| seen_sessions.insert(id))
            {
                count = count.saturating_add(1);
            }
        }
        pending_after = page.next;
        if pending_after.is_none() {
            break;
        }
    }
    Ok(count)
}
