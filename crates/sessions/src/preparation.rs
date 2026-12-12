use mochiba_state::{
    Gatehouse, ServerError, SessionRecord,
    streams::{CatalogSignal, SessionSignal},
};
use std::future::Future;

pub trait SessionPreparation {
    fn fail_prepared_session(
        &self,
        session: &SessionRecord,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl SessionPreparation for Gatehouse {
    async fn fail_prepared_session(
        &self,
        session: &SessionRecord,
        revision: u64,
    ) -> Result<(), ServerError> {
        if session.status != "preparing" {
            return Err(ServerError::Conflict);
        }
        let mut failed = session.clone();
        failed.status = "failed".into();
        failed.failure_reason =
            Some("Session preparation failed before the runtime was launched.".into());
        let release = self
            .store
            .get("session_releases", &session.id.to_string())
            .await?;
        let mut changes = vec![mochiba_state::service::change(
            "sessions",
            &session.id.to_string(),
            Some(revision),
            &failed,
        )?];
        if release.is_none() {
            changes.push(mochiba_state::service::change(
                "session_releases",
                &session.id.to_string(),
                None,
                &true,
            )?);
        }
        self.store.apply(changes).await?;
        self.streams.publish_session(
            session.id,
            SessionSignal::Status {
                status: failed.status,
                failure_reason: failed.failure_reason,
                last_sequence: failed.last_sequence,
                end_status: None,
            },
        );
        self.streams.publish_catalog(
            session.owner_id,
            CatalogSignal::Upsert {
                session_id: session.id,
            },
        );
        Ok(())
    }
}
