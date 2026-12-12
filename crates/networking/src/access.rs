use gatehouse_wire::{NetworkAccess, NetworkPolicyDefinition, TunnelDefinition};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, Versioned};
use serde::de::DeserializeOwned;
use std::{collections::BTreeSet, future::Future};

pub trait NetworkCatalog {
    fn network_policies(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<Versioned<NetworkPolicyDefinition>>, ServerError>> + Send;
    fn network_tunnels(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<Versioned<TunnelDefinition>>, ServerError>> + Send;
    fn network_policy(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Versioned<NetworkPolicyDefinition>, ServerError>> + Send;
    fn network_tunnel(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Versioned<TunnelDefinition>, ServerError>> + Send;
}

impl NetworkCatalog for Gatehouse {
    async fn network_policies(
        &self,
        actor: &Principal,
    ) -> Result<Vec<Versioned<NetworkPolicyDefinition>>, ServerError> {
        let values = network_documents(self, "network_policies").await?;
        if actor.is_admin {
            return Ok(values);
        }
        let (visible, _) = visible_network_ids(self, actor).await?;
        Ok(values
            .into_iter()
            .filter(|row: &Versioned<NetworkPolicyDefinition>| visible.contains(&row.value.id))
            .collect())
    }
    async fn network_tunnels(
        &self,
        actor: &Principal,
    ) -> Result<Vec<Versioned<TunnelDefinition>>, ServerError> {
        let values = network_documents(self, "network_tunnels").await?;
        if actor.is_admin {
            return Ok(values);
        }
        let (_, visible) = visible_network_ids(self, actor).await?;
        Ok(values
            .into_iter()
            .filter(|row: &Versioned<TunnelDefinition>| {
                visible.contains(&row.value.id)
                    && row
                        .value
                        .allowed_profiles
                        .iter()
                        .any(|id| actor.is_profile_allowed(*id))
            })
            .collect())
    }
    async fn network_policy(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Versioned<NetworkPolicyDefinition>, ServerError> {
        mochiba_state::service::ensure_name(id)?;
        if !actor.is_admin && !visible_network_ids(self, actor).await?.0.contains(id) {
            return Err(ServerError::NotFound);
        }
        let (doc, value) = self.document("network_policies", id).await?;
        Ok(Versioned {
            revision: doc.revision,
            value,
        })
    }
    async fn network_tunnel(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Versioned<TunnelDefinition>, ServerError> {
        mochiba_state::service::ensure_name(id)?;
        if !actor.is_admin && !visible_network_ids(self, actor).await?.1.contains(id) {
            return Err(ServerError::NotFound);
        }
        let (doc, value): (_, TunnelDefinition) = self.document("network_tunnels", id).await?;
        if !actor.is_admin
            && !value
                .allowed_profiles
                .iter()
                .any(|id| actor.is_profile_allowed(*id))
        {
            return Err(ServerError::NotFound);
        }
        Ok(Versioned {
            revision: doc.revision,
            value,
        })
    }
}
pub(super) async fn network_documents<T: DeserializeOwned>(
    server: &Gatehouse,
    kind: &str,
) -> Result<Vec<Versioned<T>>, ServerError> {
    let mut result = Vec::new();
    let mut after = None;
    loop {
        let page = server.store.list_page(kind, after.as_deref(), 100).await?;
        for document in page.documents {
            if result.len() >= 10_000 {
                return Err(ServerError::Unavailable);
            }
            result.push(Versioned {
                revision: document.revision,
                value: serde_json::from_value(document.value)
                    .map_err(|_| ServerError::Unavailable)?,
            });
        }
        after = page.next;
        if after.is_none() {
            return Ok(result);
        }
    }
}

async fn visible_network_ids(
    server: &Gatehouse,
    actor: &Principal,
) -> Result<(BTreeSet<String>, BTreeSet<String>), ServerError> {
    let mut policies = BTreeSet::new();
    let mut tunnels = BTreeSet::new();
    let tunnel_grants = network_documents::<TunnelDefinition>(server, "network_tunnels")
        .await?
        .into_iter()
        .map(|row| (row.value.id, row.value.allowed_profiles))
        .collect::<std::collections::BTreeMap<_, _>>();
    for row in network_documents::<Profile>(server, "profiles").await? {
        let profile = row.value;
        if profile.enabled
            && actor.is_profile_allowed(profile.id)
            && actor.is_target_allowed(&profile.execution)
        {
            if let NetworkAccess::Policy { id, .. } = profile.runtime.network {
                policies.insert(id);
            }
            tunnels.extend(profile.tunnel_ids.into_iter().filter(|id| {
                tunnel_grants
                    .get(id)
                    .is_some_and(|profiles| profiles.contains(&profile.id))
            }));
        }
    }
    Ok((policies, tunnels))
}
