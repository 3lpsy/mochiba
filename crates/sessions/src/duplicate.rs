use mochiba_networking::NetworkValidation as _;
use std::{collections::BTreeSet, future::Future};

use gatehouse_wire::{CredentialOwner, EnsureValid, ProfileId};

use mochiba_providers::ProviderAccount;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, service::change};

pub trait SessionDuplicate {
    fn duplicate_profile(
        &self,
        actor: &Principal,
        id: ProfileId,
        expected_revision: u64,
        name: String,
    ) -> impl Future<Output = Result<ProfileId, ServerError>> + Send;
}

impl SessionDuplicate for Gatehouse {
    async fn duplicate_profile(
        &self,
        actor: &Principal,
        id: ProfileId,
        expected_revision: u64,
        name: String,
    ) -> Result<ProfileId, ServerError> {
        actor.ensure_admin()?;
        id.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let name = name.trim();
        if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (source, mut profile): (_, Profile) =
            self.document("profiles", &id.to_string()).await?;
        if source.revision != expected_revision {
            return Err(ServerError::Conflict);
        }
        self.ensure_profile_network(&profile).await?;
        let target = ProfileId::new();
        profile.id = target;
        profile.name = name.into();
        let mut credentials: BTreeSet<_> = profile
            .secret_bindings
            .iter()
            .map(|binding| binding.credential_id.clone())
            .collect();
        let mut changes = vec![change("profiles", &target.to_string(), None, &profile)?];
        for tunnel_id in &profile.tunnel_ids {
            let (document, mut tunnel): (_, gatehouse_wire::TunnelDefinition) =
                self.document("network_tunnels", tunnel_id).await?;
            if !tunnel.allowed_profiles.contains(&id) {
                return Err(ServerError::Forbidden);
            }
            tunnel.allowed_profiles.insert(target);
            if tunnel.allowed_profiles.len() > 128 || changes.len() >= gatehouse_store::MAX_CHANGES
            {
                return Err(ServerError::Invalid);
            }
            changes.push(change(
                "network_tunnels",
                tunnel_id,
                Some(document.revision),
                &tunnel,
            )?);
        }
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page("provider_accounts", after.as_deref(), 100)
                .await?;
            for row in page.documents {
                let mut account: ProviderAccount =
                    serde_json::from_value(row.value).map_err(|_| ServerError::Invalid)?;
                if !account.allowed_profiles.contains(&id) {
                    continue;
                }
                if account.owner != CredentialOwner::Server
                    && account.owner != CredentialOwner::User(actor.actor_id)
                {
                    continue;
                }
                if changes.len() >= gatehouse_store::MAX_CHANGES {
                    return Err(ServerError::Invalid);
                }
                account.allowed_profiles.push(target);
                account.ensure_valid()?;
                credentials.insert(account.credential_id.clone());
                changes.push(change(
                    "provider_accounts",
                    &row.id,
                    Some(row.revision),
                    &account,
                )?);
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        if !credentials.is_empty() {
            changes.extend(
                self.vault()?
                    .prepare_profile_copy(
                        gatehouse_vault::Access {
                            actor_id: actor.actor_id,
                            is_admin: actor.is_admin,
                        },
                        id,
                        target,
                        &credentials,
                    )
                    .await?,
            );
        }
        if changes.len() > gatehouse_store::MAX_CHANGES {
            return Err(ServerError::Invalid);
        }
        self.store.apply(changes).await?;
        tracing::info!(target: "gatehouse_server::sessions::duplicate", profile_id=%target, source_profile_id=%id, "profile duplicated");
        Ok(target)
    }
}
