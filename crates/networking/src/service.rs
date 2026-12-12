use super::validation::{ensure_definition, ensure_tunnel, ensure_tunnel_destination};
use crate::{access::network_documents, validation::active_network_policy};
use gatehouse_wire::{NetworkAccess, NetworkPolicyDefinition, TunnelDefinition};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError};
use std::future::Future;

pub trait NetworkService {
    fn put_network_policy(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        value: NetworkPolicyDefinition,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn put_network_tunnel(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        value: TunnelDefinition,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn delete_network_policy(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn delete_network_tunnel(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl NetworkService for Gatehouse {
    async fn put_network_policy(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        value: NetworkPolicyDefinition,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        ensure_definition(&value)?;
        let _guard = self.mutation.lock().await;
        self.save("network_policies", &value.id, revision, &value)
            .await
    }
    async fn put_network_tunnel(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        value: TunnelDefinition,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        ensure_tunnel(&value)?;
        let _guard = self.mutation.lock().await;
        let current = self.store.get("network_tunnels", &value.id).await?;
        if current.as_ref().map(|row| row.revision) != revision {
            return Err(ServerError::Conflict);
        }
        if let Some(current) = current {
            let old: TunnelDefinition =
                serde_json::from_value(current.value).map_err(|_| ServerError::Unavailable)?;
            if !is_same_destination(&old, &value) && is_tunnel_bound(self, &value.id).await? {
                return Err(ServerError::Conflict);
            }
        }
        if value.enabled {
            let policy =
                active_network_policy(self, &value.policy_id, value.policy_revision).await?;
            ensure_tunnel_destination(&policy, value.policy_revision, &value)?;
        }
        self.save("network_tunnels", &value.id, revision, &value)
            .await
    }
    async fn delete_network_policy(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        mochiba_state::service::ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        if network_documents::<Profile>(self, "profiles").await?.iter().any(|row|matches!(&row.value.runtime.network,NetworkAccess::Policy{id:bound,..} if bound==id))
            || network_documents::<TunnelDefinition>(self, "network_tunnels").await?.iter().any(|row|row.value.policy_id==id){return Err(ServerError::Conflict);}
        delete_network_document(self, "network_policies", id, revision).await
    }
    async fn delete_network_tunnel(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        mochiba_state::service::ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        if is_tunnel_bound(self, id).await? {
            return Err(ServerError::Conflict);
        }
        delete_network_document(self, "network_tunnels", id, revision).await
    }
}
async fn is_tunnel_bound(server: &Gatehouse, id: &str) -> Result<bool, ServerError> {
    Ok(network_documents::<Profile>(server, "profiles")
        .await?
        .iter()
        .any(|row| row.value.tunnel_ids.contains(id)))
}

async fn delete_network_document(
    server: &Gatehouse,
    kind: &str,
    id: &str,
    revision: u64,
) -> Result<(), ServerError> {
    if revision == 0 {
        return Err(ServerError::Invalid);
    }
    if server.store.get(kind, id).await?.is_none() {
        return Err(ServerError::NotFound);
    }
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: kind.into(),
            id: id.into(),
            expected_revision: Some(revision),
            value: None,
        }])
        .await?;
    server.changed.notify_waiters();
    Ok(())
}
fn is_same_destination(old: &TunnelDefinition, next: &TunnelDefinition) -> bool {
    old.host == next.host
        && old.port == next.port
        && old.protocol == next.protocol
        && old.route == next.route
        && old.policy_id == next.policy_id
        && old.policy_revision == next.policy_revision
}
