use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_wire::{CredentialLease, CredentialPurpose, EnsureValid};
use orch_runtime::{LaunchSpec, RuntimeError};
use orch_secrets::{CredentialBroker, RegistryCredentials, SessionCredentialScope};
use tokio::process::Command;

use super::model::{DockerBackend, ensure_output_size};

pub(super) struct RegistryAccess {
    broker: Arc<dyn CredentialBroker>,
    lease: CredentialLease,
    scope: SessionCredentialScope,
    username: String,
}

impl DockerBackend {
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

    pub(super) async fn ensure_registry_image(
        &self,
        spec: &LaunchSpec,
    ) -> Result<(), RuntimeError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::RegistryFetch,
            async {
                let Some(access) = &self.registry_access else {
                    return Ok(());
                };
                let image = spec.container_image.as_deref().ok_or_else(|| {
                    RuntimeError::invalid("container_image", "required for registry pull")
                })?;
                if image.split('/').next() != Some(access.lease.recipient.as_str()) {
                    return Err(RuntimeError::invalid(
                        "container_image",
                        "does not match the registry grant",
                    ));
                }
                let broker = access.broker.clone();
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
                let mut command = Command::new(&self.config.executable);
                if self.kind == orch_runtime::BackendKind::Podman {
                    command
                        .arg("pull")
                        .arg("--authfile")
                        .arg(credentials.config_directory().join("config.json"));
                } else {
                    command
                        .arg("--config")
                        .arg(credentials.config_directory())
                        .arg("pull");
                }
                let output = command
                    .arg(image)
                    .output()
                    .await
                    .map_err(|error| RuntimeError::io("pull registry image", error))?;
                ensure_output_size(&output)?;
                if !output.status.success() {
                    return Err(RuntimeError::Backend("registry image pull failed".into()));
                }
                Ok(())
            },
        )
        .await
    }
}
