use crate::{Store, StoreError};
use gatehouse_wire::{ActorId, ThreadSearchPage};

impl Store {
    pub async fn search_threads(
        &self,
        actor: ActorId,
        query: &str,
        after: Option<&str>,
    ) -> Result<ThreadSearchPage, StoreError> {
        queries_threads::search(&self.database, actor, query, after)
            .await
            .map_err(|_| StoreError::Database)
    }
}

impl Store {
    pub async fn has_pending_turn(
        &self,
        session: gatehouse_wire::SessionId,
    ) -> Result<bool, StoreError> {
        queries_threads::has_pending_turn(&self.database, session)
            .await
            .map_err(|_| StoreError::Database)
    }
}
