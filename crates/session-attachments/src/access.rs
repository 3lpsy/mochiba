use gatehouse_store::Change;
use gatehouse_wire::{RequestId, SessionAction, SessionAttachment, SessionId};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord, service::change};
use std::collections::BTreeSet;

use crate::service::{AttachmentQuota, KIND_ATTACHMENTS, KIND_COUNTS, StoredAttachment};

pub(crate) async fn ensure_write_access(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
) -> Result<SessionRecord, ServerError> {
    let (_, session): (_, SessionRecord) =
        server.document("sessions", &session_id.to_string()).await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &session.start.request.profile_id.to_string())
        .await?;
    let action = SessionAction::SendInput;
    if actor.actor_id != session.owner_id
        || !actor.is_profile_allowed(profile.id)
        || !actor.is_target_allowed(&session.start.request.execution)
        || !profile.enabled
        || !profile.allowed_actions.contains(&action)
        || !session.start.request.allowed_actions.contains(&action)
    {
        return Err(ServerError::Forbidden);
    }
    if matches!(session.status.as_str(), "completed" | "failed" | "stopped") {
        return Err(ServerError::Conflict);
    }
    Ok(session)
}

pub(crate) async fn ensure_read_access(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
) -> Result<SessionRecord, ServerError> {
    let (_, session): (_, SessionRecord) =
        server.document("sessions", &session_id.to_string()).await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &session.start.request.profile_id.to_string())
        .await?;
    let can_send = profile.allowed_actions.contains(&SessionAction::SendInput)
        && session
            .start
            .request
            .allowed_actions
            .contains(&SessionAction::SendInput);
    let can_browse = profile
        .allowed_actions
        .contains(&SessionAction::BrowseFiles)
        && session
            .start
            .request
            .allowed_actions
            .contains(&SessionAction::BrowseFiles);
    if actor.actor_id != session.owner_id
        || !actor.is_profile_allowed(profile.id)
        || !actor.is_target_allowed(&session.start.request.execution)
        || !profile.enabled
        || !(can_send || can_browse)
    {
        return Err(ServerError::Forbidden);
    }
    Ok(session)
}

pub(crate) async fn list_session_attachments(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
) -> Result<Vec<SessionAttachment>, ServerError> {
    ensure_read_access(server, actor, session_id).await?;
    let prefix = format!("{session_id}-");
    let mut cursor: Option<String> = None;
    let mut items = Vec::new();
    loop {
        let page = server
            .store
            .list_prefix(KIND_ATTACHMENTS, &prefix, cursor.as_deref(), 200)
            .await?;
        for doc in page.documents {
            let stored: StoredAttachment =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if stored.owner_id == actor.actor_id && stored.attachment.session_id == session_id {
                items.push(stored.attachment);
            }
        }
        if page.next.is_none() {
            break;
        }
        cursor = page.next;
    }
    Ok(items)
}

pub(crate) async fn mark_referenced_changes(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    ids: &[RequestId],
) -> Result<Vec<Change>, ServerError> {
    let mut unique = BTreeSet::new();
    let mut changes = Vec::new();
    for id in ids {
        if !unique.insert(*id) {
            continue;
        }
        let key = format!("{session_id}-{id}");
        let (doc, mut stored): (_, StoredAttachment) =
            server.document(KIND_ATTACHMENTS, &key).await?;
        if stored.owner_id != actor.actor_id || stored.attachment.session_id != session_id {
            return Err(ServerError::Forbidden);
        }
        if !stored.is_referenced {
            stored.is_referenced = true;
            changes.push(change(KIND_ATTACHMENTS, &key, Some(doc.revision), &stored)?);
        }
    }
    Ok(changes)
}

pub(crate) async fn delete_unreferenced(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
    attachment_id: RequestId,
) -> Result<(), ServerError> {
    let _guard = server.mutation.lock().await;
    ensure_write_access(server, actor, session_id).await?;
    let key = format!("{session_id}-{attachment_id}");
    let (doc, stored): (_, StoredAttachment) = server.document(KIND_ATTACHMENTS, &key).await?;
    if stored.owner_id != actor.actor_id || stored.attachment.session_id != session_id {
        return Err(ServerError::Forbidden);
    }
    if stored.is_referenced {
        return Err(ServerError::Conflict);
    }
    let mut changes = vec![Change {
        kind: KIND_ATTACHMENTS.into(),
        id: key,
        expected_revision: Some(doc.revision),
        value: None,
    }];
    if let Some(counter_doc) = server
        .store
        .get(KIND_COUNTS, &session_id.to_string())
        .await?
    {
        let mut quota: AttachmentQuota =
            serde_json::from_value(counter_doc.value).map_err(|_| ServerError::Unavailable)?;
        quota.count = quota.count.saturating_sub(1);
        quota.total_bytes = quota
            .total_bytes
            .saturating_sub(stored.attachment.byte_size);
        changes.push(change(
            KIND_COUNTS,
            &session_id.to_string(),
            Some(counter_doc.revision),
            &quota,
        )?);
    }
    server.store.apply(changes).await?;
    let _ = server
        .attachments()?
        .remove_attachment(session_id, attachment_id)
        .await;
    Ok(())
}

pub(crate) async fn read_chunk_for_machine(
    server: &Gatehouse,
    machine_id: &str,
    session_id: SessionId,
    attachment_id: RequestId,
    offset: u64,
    max_len: usize,
) -> Result<(Vec<u8>, u64), ServerError> {
    let (_, session): (_, SessionRecord) =
        server.document("sessions", &session_id.to_string()).await?;
    if session.machine_id != machine_id {
        return Err(ServerError::Forbidden);
    }
    let (_, stored): (_, StoredAttachment) = server
        .document(KIND_ATTACHMENTS, &format!("{session_id}-{attachment_id}"))
        .await?;
    if stored.attachment.session_id != session_id {
        return Err(ServerError::Forbidden);
    }
    server
        .attachments()?
        .read_blob_range(session_id, attachment_id, offset, max_len)
        .await
}
