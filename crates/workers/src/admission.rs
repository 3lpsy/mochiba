use mochiba_state::{Gatehouse, Principal, ServerError, workers::Record};
use std::future::Future;

pub trait WorkerAdmission {
    fn is_general_worker(
        &self,
        machine: &mochiba_state::Machine,
        actor: &Principal,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
    fn ensure_worker_assignment(
        &self,
        machine: &mochiba_state::Machine,
        actor: &Principal,
        session: gatehouse_wire::SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkerAdmission for Gatehouse {
    async fn is_general_worker(
        &self,
        machine: &mochiba_state::Machine,
        actor: &Principal,
    ) -> Result<bool, ServerError> {
        let Some(id) = &machine.deployment_id else {
            return Ok(true);
        };
        let (_, row): (_, Record) = self.document("worker_leases", id).await?;
        Ok(row.lease.owner == actor.actor_id
            && row.is_live(mochiba_state::service::now())
            && row.lease.session_id.is_none())
    }
    async fn ensure_worker_assignment(
        &self,
        machine: &mochiba_state::Machine,
        actor: &Principal,
        session: gatehouse_wire::SessionId,
    ) -> Result<(), ServerError> {
        if let Some(id) = &machine.deployment_id {
            let (_, row): (_, Record) = self.document("worker_leases", id).await?;
            if row.lease.owner != actor.actor_id
                || !row.is_live(mochiba_state::service::now())
                || row
                    .lease
                    .session_id
                    .is_some_and(|expected| expected != session)
            {
                return Err(ServerError::Forbidden);
            }
        }
        Ok(())
    }
}
