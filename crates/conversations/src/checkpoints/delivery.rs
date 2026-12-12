use super::workspace::Reservation;
use crate::ConversationCheckpointsRecords as _;
use gatehouse_wire::{FilesystemRequest, SessionAction, SessionId};
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workspaces::WorkspaceBindings as _;
use std::future::Future;

pub trait ConversationCheckpointsDelivery {
    fn ensure_restore_delivery(
        &self,
        machine: &mochiba_state::Machine,
        request: &FilesystemRequest,
        manifest: &mochiba_checkpoint::ArchiveManifest,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ConversationCheckpointsDelivery for Gatehouse {
    async fn ensure_restore_delivery(
        &self,
        machine: &mochiba_state::Machine,
        request: &FilesystemRequest,
        manifest: &mochiba_checkpoint::ArchiveManifest,
    ) -> Result<(), ServerError> {
        let (_, reservation): (_, Reservation) = self
            .document("checkpoint_restores", &request.session_id.to_string())
            .await?;
        let (_, record): (_, mochiba_filesystem::FilesystemRecord) = self
            .document("filesystem_requests", &request.request_id.to_string())
            .await?;
        let (_, user): (_, mochiba_accounts::User) = self
            .document("users", &request.actor_id.to_string())
            .await?;
        if !user.enabled
            || user.principal.actor_id != request.actor_id
            || request.request_id != reservation.request
            || request != &record.request
            || record.machine_id != machine.id
            || record.runtime_epoch != machine.runtime_epoch
        {
            return Err(ServerError::Forbidden);
        }
        let checkpoint = reservation.checkpoint;
        let (_, key): (_, String) = self
            .document(
                "checkpoint_files",
                &format!("{}-{:020}", checkpoint.session_id, checkpoint.sequence),
            )
            .await?;
        if key != manifest.sha256 {
            return Err(ServerError::Forbidden);
        }
        let target = ensure_restore_access(
            self,
            &user.principal,
            checkpoint.session_id,
            request.session_id,
        )
        .await?;
        if target.machine_id != machine.id {
            return Err(ServerError::Forbidden);
        }
        Ok(())
    }
}
pub(super) async fn ensure_restore_access(
    server: &Gatehouse,
    actor: &Principal,
    source: SessionId,
    destination: SessionId,
) -> Result<mochiba_state::SessionRecord, ServerError> {
    let source = server
        .checkpoint_access(actor, source, SessionAction::BrowseFiles)
        .await?;
    server
        .ensure_session_workspace_access(actor, &source)
        .await?;
    server
        .checkpoint_access(actor, destination, SessionAction::SendInput)
        .await?;
    server
        .checkpoint_access(actor, destination, SessionAction::BrowseFiles)
        .await?;
    let target = server
        .checkpoint_access(actor, destination, SessionAction::CreateFiles)
        .await?;
    server
        .ensure_session_workspace_runtime_access(actor, &target)
        .await?;
    Ok(target)
}
