use super::revert::remove;
use crate::{
    ConversationCheckpointsRecords as _, ConversationEndAccess as _, ConversationRecords as _,
    checkpoints::revert::ensure_revert_idle, end_access::ensure_end_access,
};
use gatehouse_conversation::{Conversation, RevertThread};
use gatehouse_wire::{SessionAction, SessionId};
use mochiba_goal_store::GoalRecords as _;
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{change, now},
};
use mochiba_workspaces::WorkspaceBindings as _;
pub(super) async fn publish_revert(
    server: &Gatehouse,
    actor: &Principal,
    root: SessionId,
    request: &RevertThread,
    fingerprint: &str,
    reservation: u64,
) -> Result<Conversation, ServerError> {
    let _guard = server.mutation.lock().await;
    let dest = request.replacement.destination;
    let id = root.to_string();
    let reservation_row = server
        .store
        .get("thread_revert_pending", &id)
        .await?
        .ok_or(ServerError::Conflict)?;
    if reservation_row.revision != reservation
        || reservation_row.value["fingerprint"] != fingerprint
    {
        return Err(ServerError::Conflict);
    }
    let old = server.conversation(actor, root).await?;
    if old.active_session_id != request.expected_active || old.transition.is_some() {
        return Err(ServerError::Conflict);
    }
    server.ensure_session_not_ending(root).await?;
    ensure_revert_idle(
        server,
        actor,
        &ensure_end_access(server, actor, old.active_session_id).await?,
        request.expected_sequence,
    )
    .await?;
    let destination = server
        .checkpoint_access(actor, dest, SessionAction::SendInput)
        .await?;
    if destination.start.request.profile_id != old.profile_id {
        return Err(ServerError::Forbidden);
    }
    server
        .ensure_session_workspace_runtime_access(actor, &destination)
        .await?;
    let mut head = server.conversation(actor, dest).await?;
    if head.id != dest || head.active_session_id != dest || head.children.len() != 1 {
        return Err(ServerError::Conflict);
    }
    let map = server
        .store
        .get("session_conversations", &dest.to_string())
        .await?
        .ok_or(ServerError::Conflict)?;
    let (pending, mut transfer): (_, super::super::commands::PendingTransfer) = server
        .document("conversation_transfers", &dest.to_string())
        .await?;
    if transfer.command_id.is_some() {
        return Err(ServerError::Conflict);
    }
    transfer.conversation_id = root;
    head.id = root;
    head.history_scope = Some(dest);
    let prior = server.store.get("conversations", &id).await?;
    let mut changes = vec![
        change("conversations", &id, prior.map(|p| p.revision), &head)?,
        change(
            "session_conversations",
            &dest.to_string(),
            Some(map.revision),
            &root,
        )?,
        change(
            "conversation_transfers",
            &dest.to_string(),
            Some(pending.revision),
            &transfer,
        )?,
        change(
            "thread_revisions",
            &format!("{root}-{dest}"),
            None,
            &serde_json::json!({"previous":old,"replacement":dest,"fingerprint":fingerprint,"reverted_at":now()}),
        )?,
        remove("thread_revert_pending", &id, reservation),
        server.conversation_lifecycle_fence(root).await?,
    ];
    if server.conversation_id(root).await?.is_none() {
        changes.push(change("session_conversations", &id, None, &root)?);
    }
    for child in &old.children {
        ensure_end_access(server, actor, child.session_id).await?;
        changes.push(change(
            "reverted_workers",
            &child.session_id.to_string(),
            None,
            actor,
        )?);
    }
    changes.extend(
        server
            .reverted_goal_changes(old.active_session_id, dest)
            .await?,
    );
    server.store.apply(changes).await?;
    server.changed.notify_waiters();
    Ok(head)
}
