use crate::SessionAdmission as _;
use std::future::Future;

use gatehouse_wire::EventEnvelope;
use mochiba_state::{Gatehouse, Principal, ServerError};
pub trait SessionEvents {
    fn session_events(
        &self,
        actor: &Principal,
        id: &str,
        after: u64,
    ) -> impl Future<Output = Result<Vec<EventEnvelope>, ServerError>> + Send;
}

impl SessionEvents for Gatehouse {
    async fn session_events(
        &self,
        actor: &Principal,
        id: &str,
        after: u64,
    ) -> Result<Vec<EventEnvelope>, ServerError> {
        self.session(actor, id).await?;
        let mut events = Vec::new();
        for document in self
            .store
            .list_prefix(
                "session_events",
                &format!("{id}-"),
                Some(&format!("{id}-{after:020}")),
                100,
            )
            .await?
            .documents
        {
            let event: EventEnvelope =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if event.session_id.to_string() == id && event.sequence > after {
                events.push(event);
            }
        }
        events.sort_by_key(|event| event.sequence);
        Ok(events)
    }
}
