use crate::{
    ConversationArchive as _,
    checkpoints::{
        archive::checkpoint_archive_manifest, delivery::ensure_restore_access,
        records::checkpoint_origin, revert::ensure_no_revert,
    },
};
use gatehouse_conversation::{RestoreCheckpoint, TurnCheckpoint};
use gatehouse_wire::{FilesystemOperation, FilesystemRequest, RequestId, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workspaces::WorkspaceBindings as _;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Reservation {
    pub(super) checkpoint: TurnCheckpoint,
    pub(super) request: RequestId,
}

pub(crate) async fn ensure_checkpoint_ready(
    server: &Gatehouse,
    id: SessionId,
) -> Result<(), ServerError> {
    ensure_no_revert(server, id).await?;
    if server
        .store
        .get("checkpoint_forks", &id.to_string())
        .await?
        .is_some()
        && checkpoint_origin(server, id).await?.is_none()
    {
        return Err(ServerError::Conflict);
    }
    ensure_no_file_restore(server, id).await
}

pub(super) async fn ensure_no_file_restore(
    server: &Gatehouse,
    id: SessionId,
) -> Result<(), ServerError> {
    if server
        .store
        .get("checkpoint_restores", &id.to_string())
        .await?
        .is_some()
    {
        return Err(ServerError::Conflict);
    }
    Ok(())
}

pub(super) async fn restore_workspace_files(
    server: &Gatehouse,
    actor: &Principal,
    checkpoint: TurnCheckpoint,
    request: &RestoreCheckpoint,
) -> Result<(), ServerError> {
    let id = request.destination.to_string();
    let Some((reservation, revision)) =
        reserve_workspace_restore(server, actor, checkpoint, request, &id).await?
    else {
        return Ok(());
    };
    let result = dispatch_workspace_restore(server, actor, &reservation, request.destination).await;
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            let _guard = server.mutation.lock().await;
            if server
                .store
                .get("filesystem_requests", &reservation.request.to_string())
                .await?
                .is_none()
                && server
                    .store
                    .get("checkpoint_restores", &id)
                    .await?
                    .is_some_and(|row| row.revision == revision)
            {
                server
                    .store
                    .apply(vec![delete_reservation(&id, revision)])
                    .await?;
            }
            return Err(error);
        }
    };
    match result {
        orch_control::FilesystemOutcome::Success {
            response: gatehouse_wire::FilesystemResponse::RestoredWorkspace,
        } => Ok(()),
        orch_control::FilesystemOutcome::Failed { .. } => {
            server
                .store
                .apply(vec![delete_reservation(&id, revision)])
                .await?;
            Err(ServerError::Conflict)
        }
        orch_control::FilesystemOutcome::Success { .. } => Err(ServerError::Unavailable),
    }
}

async fn dispatch_workspace_restore(
    server: &Gatehouse,
    actor: &Principal,
    reservation: &Reservation,
    destination: SessionId,
) -> Result<orch_control::FilesystemOutcome, ServerError> {
    let checkpoint = reservation.checkpoint;
    let (_, blob): (_, String) = server
        .document(
            "checkpoint_files",
            &format!("{}-{:020}", checkpoint.session_id, checkpoint.sequence),
        )
        .await?;
    let manifest = checkpoint_archive_manifest(server, &blob).await?;
    let mut operation = FilesystemOperation::RestoreWorkspaceArchive {
        manifest: manifest.clone(),
    };
    if let Some(row) = server
        .store
        .get("filesystem_requests", &reservation.request.to_string())
        .await?
    {
        let record: mochiba_filesystem::FilesystemRecord =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        if let FilesystemOperation::RestoreWorkspace { workspace } = record.request.operation {
            if workspace.manifest() != manifest {
                return Err(ServerError::Conflict);
            }
            operation = FilesystemOperation::RestoreWorkspace { workspace };
        }
    }
    server
        .archive_operation(
            actor,
            FilesystemRequest {
                request_id: reservation.request,
                actor_id: actor.actor_id,
                session_id: destination,
                root_id: "workspace".into(),
                path: String::new(),
                operation,
            },
        )
        .await
}

async fn reserve_workspace_restore(
    server: &Gatehouse,
    actor: &Principal,
    checkpoint: TurnCheckpoint,
    request: &RestoreCheckpoint,
    id: &str,
) -> Result<Option<(Reservation, u64)>, ServerError> {
    let _guard = server.mutation.lock().await;
    let target =
        ensure_restore_access(server, actor, checkpoint.session_id, request.destination).await?;
    if !checkpoint.has_workspace_changeset
        || !server
            .workspace_session_binding(target.id)
            .await?
            .is_some_and(|binding| binding.is_managed && binding.checkpoint_rules.is_some())
    {
        return Err(ServerError::Conflict);
    }
    if let Some(origin) = checkpoint_origin(server, target.id).await? {
        return if origin.checkpoint == checkpoint && origin.scope == request.scope {
            Ok(None)
        } else {
            Err(ServerError::Conflict)
        };
    }
    ensure_fresh_checkpoint_destination(server, target.id, &target.status).await?;
    let prior = server.store.get("checkpoint_restores", id).await?;
    if let Some(prior) = prior {
        let reservation: Reservation =
            serde_json::from_value(prior.value).map_err(|_| ServerError::Unavailable)?;
        if reservation.checkpoint != checkpoint {
            return Err(ServerError::Conflict);
        }
        Ok(Some((reservation, prior.revision)))
    } else {
        let reservation = Reservation {
            checkpoint,
            request: RequestId::new(),
        };
        server
            .save("checkpoint_restores", id, None, &reservation)
            .await?;
        let revision = server
            .store
            .get("checkpoint_restores", id)
            .await?
            .ok_or(ServerError::Unavailable)?
            .revision;
        Ok(Some((reservation, revision)))
    }
}

pub(super) async fn ensure_fresh_checkpoint_destination(
    server: &Gatehouse,
    id: SessionId,
    status: &str,
) -> Result<(), ServerError> {
    if server.conversation_id(id).await?.is_some()
        || status != "ready"
        || !server
            .store
            .list_prefix("session_messages", &format!("{id}-"), None, 1)
            .await?
            .documents
            .is_empty()
    {
        return Err(ServerError::Conflict);
    }
    Ok(())
}
pub(super) fn delete_reservation(id: &str, revision: u64) -> gatehouse_store::Change {
    gatehouse_store::Change {
        kind: "checkpoint_restores".into(),
        id: id.into(),
        expected_revision: Some(revision),
        value: None,
    }
}
