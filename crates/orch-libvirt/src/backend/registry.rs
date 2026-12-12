use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_wire::{CredentialLease, CredentialPurpose, EnsureValid};
use orch_runtime::RuntimeError;
use orch_secrets::{CredentialBroker, RegistryCredentials, SessionCredentialScope};

use super::model::LibvirtBackend;

pub(super) struct RegistryAccess {
    broker: Arc<dyn CredentialBroker>,
    lease: CredentialLease,
    scope: SessionCredentialScope,
    username: String,
}

impl LibvirtBackend {
    /// Configure one session's registry grant; authorization is checked again before pulling.
    pub fn with_registry_access(
        mut self,
        broker: Arc<dyn CredentialBroker>,
        lease: CredentialLease,
        scope: SessionCredentialScope,
        username: String,
    ) -> Result<Self, RuntimeError> {
        lease
            .ensure_valid()
            .map_err(|_| RuntimeError::invalid("registry", "invalid credential lease"))?;
        if lease.purpose != CredentialPurpose::RegistryPull {
            return Err(RuntimeError::invalid(
                "registry",
                "requires a registry pull grant",
            ));
        }
        self.registry_access = Some(RegistryAccess {
            broker,
            lease,
            scope,
            username,
        });
        Ok(self)
    }

    pub(super) async fn redeem_registry_credentials(
        &self,
        image_ref: &str,
    ) -> Result<Option<RegistryCredentials>, RuntimeError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::RegistryFetch,
            async {
                let Some(access) = &self.registry_access else {
                    return Ok(None);
                };
                if image_ref.split('/').next() != Some(access.lease.recipient.as_str()) {
                    return Err(RuntimeError::invalid(
                        "container_image",
                        "does not match the registry grant",
                    ));
                }
                let broker = Arc::clone(&access.broker);
                let lease = access.lease.clone();
                let scope = access.scope.clone();
                let username = access.username.clone();
                let credentials = tokio::task::spawn_blocking(
                    gatehouse_trace_context::in_current_context_blocking(move || {
                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(|_| RuntimeError::Backend("system clock unavailable".into()))?
                            .as_secs();
                        RegistryCredentials::redeem(broker.as_ref(), &lease, &scope, &username, now)
                            .map_err(|error| RuntimeError::Backend(error.to_string()))
                    }),
                )
                .await
                .map_err(|_| {
                    RuntimeError::Backend("registry authorization task failed".into())
                })??;
                Ok(Some(credentials))
            },
        )
        .await
    }
}
