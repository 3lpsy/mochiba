use crate::{GitAccess as _, push::publish_git};
use gatehouse_wire::{ActorId, ForgePermission, ForgeSubmission, SessionId};
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{digest, now},
};
use serde::{Deserialize, Serialize};
use std::future::Future;
#[derive(Serialize, Deserialize)]
struct Receipt {
    actor: ActorId,
    session: SessionId,
    repository: String,
    permission: ForgePermission,
    digest: String,
    started: u64,
    finished: Option<u64>,
    succeeded: bool,
}
pub trait GitReceipts {
    fn submit_forge(
        &self,
        actor: &Principal,
        session: SessionId,
        request: &ForgeSubmission,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl GitReceipts for Gatehouse {
    async fn submit_forge(
        &self,
        actor: &Principal,
        session: SessionId,
        request: &ForgeSubmission,
    ) -> Result<(), ServerError> {
        use gatehouse_wire::{EnsureValid, ForgeAction};
        if !request.action.is_valid() || request.request_id.ensure_valid().is_err() {
            return Err(ServerError::Invalid);
        }
        let connection = self
            .forge_connection(actor, session, true)
            .await?
            .ok_or(ServerError::Forbidden)?;
        let permission = request.action.permission();
        if !connection.permissions.contains(&permission) {
            return Err(ServerError::Forbidden);
        }
        let id = request.request_id.to_string();
        let hash = digest(&serde_json::to_vec(&request.action).map_err(|_| ServerError::Invalid)?);
        let mut receipt = Receipt {
            actor: actor.actor_id,
            session,
            repository: connection.repository.clone(),
            permission,
            digest: hash,
            started: now(),
            finished: None,
            succeeded: false,
        };
        {
            let _lock = self.mutation.lock().await;
            if let Some(doc) = self.store.get("forge_actions", &id).await? {
                let old: Receipt =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                return if old.actor == receipt.actor
                    && old.session == session
                    && old.digest == receipt.digest
                    && old.repository == receipt.repository
                    && old.succeeded
                {
                    Ok(())
                } else {
                    Err(ServerError::Conflict)
                };
            }
            self.save("forge_actions", &id, None, &receipt).await?;
        }
        let result = match &request.action {
            ForgeAction::Push { branch, head } => {
                publish_git(self, actor, session, branch, head).await
            }
            action => connection
                .act(action)
                .await
                .map_err(|error| crate::forge_error(&error)),
        };
        let doc = self
            .store
            .get("forge_actions", &id)
            .await?
            .ok_or(ServerError::Unavailable)?;
        receipt.succeeded = result.is_ok();
        receipt.finished = Some(now());
        self.save("forge_actions", &id, Some(doc.revision), &receipt)
            .await?;
        tracing::info!(target: "gatehouse_server::source_control::receipts", actor_id=%actor.actor_id,session_id=%session,request_id=%id,?permission,succeeded=receipt.succeeded,"repository action");
        result
    }
}
