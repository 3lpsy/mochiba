use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::{AuthRefreshMetadata, CredentialLease, EnsureValid};
use orch_runtime::SecretString;
use orch_secrets::{AuthRefresher, CredentialBroker, SecretError, SessionCredentialScope};

use super::run::load_identity;
use crate::IdentityConnector;

pub struct RemoteCredentialBroker {
    connector: Arc<IdentityConnector>,
}

impl RemoteCredentialBroker {
    pub fn new(connector: Arc<IdentityConnector>) -> Self {
        Self { connector }
    }
}

impl CredentialBroker for RemoteCredentialBroker {
    fn redeem(
        &self,
        lease: &CredentialLease,
        scope: &SessionCredentialScope,
        now: u64,
    ) -> Result<SecretString, SecretError> {
        lease.ensure_valid().map_err(|_| SecretError::Invalid)?;
        if lease.actor_id != scope.actor_id
            || lease.session_id != scope.session_id
            || lease.orchestrator_id != scope.orchestrator_id
            || lease.profile_id != scope.profile_id
            || lease.harness != scope.harness
            || now >= lease.expires_at_unix_seconds
        {
            return Err(SecretError::Denied);
        }
        let identity = load_identity(self.connector.identity_directory())
            .map_err(|_| SecretError::Unavailable)?;
        if identity.identity.binding.orchestrator_id.to_string() != scope.orchestrator_id
            || identity.identity.binding.profile_id != scope.profile_id
        {
            return Err(SecretError::Denied);
        }
        // A dedicated thread supports the synchronous broker boundary without nesting Tokio runtimes.
        std::thread::scope(|threads| {
            threads
                .spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| SecretError::Unavailable)?;
                    runtime.block_on(async {
                        self.connector
                            .redeem(lease)
                            .await
                            .map_err(|error| match error {
                                crate::ControlError::Unauthorized => SecretError::Denied,
                                _ => SecretError::Unavailable,
                            })
                    })
                })
                .join()
                .map_err(|_| SecretError::Unavailable)?
        })
    }
}

#[async_trait]
impl AuthRefresher for RemoteCredentialBroker {
    async fn refresh_auth(
        &self,
        metadata: &AuthRefreshMetadata,
        auth: &SecretString,
    ) -> Result<u64, SecretError> {
        metadata.ensure_valid().map_err(|_| SecretError::Invalid)?;
        self.connector
            .refresh_auth(metadata, auth)
            .await
            .map_err(|error| match error {
                crate::ControlError::Unauthorized => SecretError::Denied,
                crate::ControlError::Conflict => SecretError::Conflict,
                crate::ControlError::Invalid => SecretError::Invalid,
                _ => SecretError::Unavailable,
            })
    }
}
