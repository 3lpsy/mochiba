use crate::references::{
    is_account_referenced, is_credential_referenced, is_profile_referenced, is_provider_referenced,
};
use gatehouse_store::Change;
use gatehouse_vault::Access;
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;

/// Administrator deletes of declarative records. Each refuses with `Conflict` on a stale
/// revision or while another record or a live session still names the target.
pub trait ConfigRemoval {
    fn delete_provider(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn delete_provider_account(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn delete_profile(
        &self,
        actor: &Principal,
        id: gatehouse_wire::ProfileId,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn delete_credential(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn delete_team(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl ConfigRemoval for Gatehouse {
    async fn delete_provider(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        mochiba_state::ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        let _vault_guard = match &self.vault {
            Some(vault) => Some(vault.provider_mutation_guard().await),
            None => None,
        };
        ensure_revision(self, "providers", id, revision).await?;
        if is_provider_referenced(self, id).await? {
            return Err(ServerError::Conflict);
        }
        tombstone(self, actor, "providers", id, revision).await
    }

    async fn delete_provider_account(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        mochiba_state::ensure_name(id)?;
        let _guard = self.mutation.lock().await;
        ensure_revision(self, "provider_accounts", id, revision).await?;
        if is_account_referenced(self, id).await? {
            return Err(ServerError::Conflict);
        }
        tombstone(self, actor, "provider_accounts", id, revision).await
    }

    async fn delete_profile(
        &self,
        actor: &Principal,
        id: gatehouse_wire::ProfileId,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        let id = id.to_string();
        let _guard = self.mutation.lock().await;
        ensure_revision(self, "profiles", &id, revision).await?;
        if is_profile_referenced(self, &id).await? {
            return Err(ServerError::Conflict);
        }
        tombstone(self, actor, "profiles", &id, revision).await
    }

    async fn delete_credential(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        mochiba_state::ensure_name(id)?;
        let vault = self.vault()?;
        let _guard = self.mutation.lock().await;
        if is_credential_referenced(self, id).await? {
            // A missing credential answers 404 before any reference is reported.
            vault.get(access(actor), id).await?;
            return Err(ServerError::Conflict);
        }
        vault.delete(access(actor), id, revision).await?;
        self.changed.notify_waiters();
        tracing::info!(target: "gatehouse_server::removal", kind = "credentials", id, actor_id = %actor.actor_id, "deleted");
        Ok(())
    }

    async fn delete_team(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        mochiba_state::ensure_name(id)?;
        let vault = self.vault()?;
        // Workspace access lists and credential grants name teams as permissions, never blocking.
        let _guard = self.mutation.lock().await;
        vault.delete_team(access(actor), id, revision).await?;
        self.changed.notify_waiters();
        tracing::info!(target: "gatehouse_server::removal", kind = "teams", id, actor_id = %actor.actor_id, "deleted");
        Ok(())
    }
}

fn access(actor: &Principal) -> Access {
    Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    }
}

/// Absent or tombstoned answers 404 before a stale revision answers 409.
async fn ensure_revision(
    server: &Gatehouse,
    kind: &str,
    id: &str,
    revision: u64,
) -> Result<(), ServerError> {
    let document = server
        .store
        .get(kind, id)
        .await?
        .ok_or(ServerError::NotFound)?;
    if document.revision == revision {
        Ok(())
    } else {
        Err(ServerError::Conflict)
    }
}

async fn tombstone(
    server: &Gatehouse,
    actor: &Principal,
    kind: &str,
    id: &str,
    revision: u64,
) -> Result<(), ServerError> {
    server
        .store
        .apply(vec![Change {
            kind: kind.into(),
            id: id.into(),
            expected_revision: Some(revision),
            value: None,
        }])
        .await?;
    server.changed.notify_waiters();
    tracing::info!(target: "gatehouse_server::removal", kind, id, actor_id = %actor.actor_id, "deleted");
    Ok(())
}
