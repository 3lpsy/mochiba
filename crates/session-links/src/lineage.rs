use gatehouse_wire::SessionId;
use mochiba_state::{Gatehouse, ServerError};
use std::future::Future;

pub trait SessionLineage {
    fn ensure_session_not_ending(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn conversation_id(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<Option<SessionId>, ServerError>> + Send;
    fn continuation_parent(
        &self,
        session: SessionId,
    ) -> impl Future<Output = Result<Option<SessionId>, ServerError>> + Send;
}

impl SessionLineage for Gatehouse {
    async fn ensure_session_not_ending(&self, session: SessionId) -> Result<(), ServerError> {
        let root = self.conversation_id(session).await?.unwrap_or(session);
        if self
            .store
            .get("session_endings", &root.to_string())
            .await?
            .is_some()
        {
            return Err(ServerError::Conflict);
        }
        Ok(())
    }
    async fn conversation_id(&self, session: SessionId) -> Result<Option<SessionId>, ServerError> {
        self.store
            .get("session_conversations", &session.to_string())
            .await?
            .map(|row| serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable))
            .transpose()
    }
    async fn continuation_parent(
        &self,
        session: SessionId,
    ) -> Result<Option<SessionId>, ServerError> {
        self.store
            .get("continuation_parents", &session.to_string())
            .await?
            .map(|row| serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable))
            .transpose()
    }
}
