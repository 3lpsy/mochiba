use super::queue::{Entry, Receipt};
use crate::FollowupQueue as _;
use gatehouse_store::Change;
use gatehouse_wire::{CommandId, FollowupDelivery, SessionId};
use mochiba_state::{Gatehouse, Principal, ServerError};
use serde::Deserialize;
use std::future::Future;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    pub expected: Option<CommandId>,
    #[serde(default)]
    pub is_dispatched: bool,
}

pub trait FollowupRemoval {
    fn remove_followup(
        &self,
        actor: &Principal,
        session: SessionId,
        id: CommandId,
        removal: Removal,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl FollowupRemoval for Gatehouse {
    async fn remove_followup(
        &self,
        actor: &Principal,
        session: SessionId,
        id: CommandId,
        removal: Removal,
    ) -> Result<(), ServerError> {
        if removal.is_dispatched && removal.expected.is_none() {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let root = self.followup_thread(actor, session).await?.id;
        let Some(stored) = self
            .store
            .get("followup_receipts", &format!("{root}-{id}"))
            .await?
        else {
            return Ok(());
        };
        let mut receipt: Receipt =
            serde_json::from_value(stored.value).map_err(|_| ServerError::Unavailable)?;
        let Some(row) = self.store.get("followups", &receipt.key).await? else {
            let command = receipt.command;
            if !receipt.is_removed
                && !removal.is_dispatched
                && self
                    .store
                    .get("commands", &command.to_string())
                    .await?
                    .is_some()
            {
                return Err(ServerError::Conflict);
            }
            return Ok(());
        };
        let entry: Entry =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        if removal
            .expected
            .is_some_and(|expected| expected != entry.item.command_id)
            || (matches!(entry.item.delivery, FollowupDelivery::Dispatched { .. })
                && !removal.is_dispatched)
        {
            return Err(ServerError::Conflict);
        }
        receipt.is_removed = true;
        let removed = mochiba_state::service::change(
            "followup_receipts",
            &stored.id,
            Some(stored.revision),
            &receipt,
        )?;
        self.store
            .apply(vec![
                removed,
                Change {
                    kind: "followups".into(),
                    id: receipt.key,
                    expected_revision: Some(row.revision),
                    value: None,
                },
            ])
            .await?;
        Ok(())
    }
}
