use gatehouse_wire::RequestId;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError, now, workers::Record};

pub trait MachineAccess {
    fn ensure_connection(
        &self,
        machine: &Machine,
        connection: RequestId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn ensure_worker_access(
        &self,
        id: Option<&str>,
        actor: Option<&Principal>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl MachineAccess for Gatehouse {
    async fn ensure_connection(
        &self,
        machine: &Machine,
        connection: RequestId,
    ) -> Result<(), ServerError> {
        self.ensure_worker_access(machine.deployment_id.as_deref(), None)
            .await?;
        if machine.connection_id != Some(connection)
            || machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
        {
            return Err(ServerError::Forbidden);
        }
        let (_, profile): (_, Profile) = self
            .document("profiles", &machine.profile_id.to_string())
            .await?;
        if !profile.enabled {
            return Err(ServerError::Forbidden);
        }
        Ok(())
    }

    async fn ensure_worker_access(
        &self,
        id: Option<&str>,
        actor: Option<&Principal>,
    ) -> Result<(), ServerError> {
        if let Some(id) = id {
            let (_, record): (_, Record) = self.document("worker_leases", id).await?;
            if !record.is_live(now()) || actor.is_some_and(|p| p.actor_id != record.lease.owner) {
                return Err(ServerError::Forbidden);
            }
        }
        Ok(())
    }
}
