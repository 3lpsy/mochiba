use crate::{end_access::ensure_end_access, end_dispatch::dispatch_end_child};
use gatehouse_wire::SessionId;
use mochiba_accounts::User;
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;
pub trait ConversationCheckpointsRetire {
    fn retire_reverted_workers(&self) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ConversationCheckpointsRetire for Gatehouse {
    async fn retire_reverted_workers(&self) -> Result<(), ServerError> {
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page("reverted_workers", after.as_deref(), 32)
                .await?;
            for row in page.documents {
                let grant: Principal =
                    serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
                let id: SessionId = row.id.parse().map_err(|_| ServerError::Unavailable)?;
                if self.store.get("session_releases", &row.id).await?.is_some() {
                    self.store
                        .apply(vec![super::revert::remove(
                            "reverted_workers",
                            &row.id,
                            row.revision,
                        )])
                        .await?;
                    continue;
                }
                let (_, user): (_, User) =
                    self.document("users", &grant.actor_id.to_string()).await?;
                if !user.enabled || ensure_end_access(self, &grant, id).await.is_err() {
                    continue;
                }
                if let Ok(session) = ensure_end_access(self, &user.principal, id).await {
                    let _ = dispatch_end_child(self, &session).await;
                }
            }
            after = page.next;
            if after.is_none() {
                return Ok(());
            }
        }
    }
}
