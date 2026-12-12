use std::collections::BTreeSet;
use std::sync::Arc;

use gatehouse_wire::RuntimeCapability;
use orch_network::NetworkEnforcer as _;
use orch_runtime::{
    LaunchSpec, NetworkPolicy, ProcessInspection, RuntimeError, RuntimeIdentity,
    StagedWorkspaceInput,
};

use super::model::KubernetesBackend;
use crate::client::{PodObject, inspect_pod_status};
use crate::manifests::ensure_supported_auth_harness;
use crate::process::{KubernetesProcess, ProcessParams};
use crate::ws::{AttachAttempt, connect_attach};

impl KubernetesBackend {
    pub(super) fn enforced_capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
        ]);
        if self.config.is_exec_pty_enabled {
            caps.insert(RuntimeCapability::Pty);
        }
        if self.enforcer.is_verified() {
            caps.insert(RuntimeCapability::NetworkIsolation);
        }
        caps
    }

    pub(super) fn ensure_launch_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        spec.ensure_valid()?;
        if !spec
            .required_capabilities
            .is_subset(&self.enforced_capabilities())
        {
            return Err(RuntimeError::Unsupported(
                "required Kubernetes runtime capability",
            ));
        }
        let image = spec
            .container_image
            .as_deref()
            .or(self.config.default_image.as_deref())
            .ok_or_else(|| RuntimeError::invalid("container_image", "is required"))?;
        if orch_image_ref::ensure_digest_pinned(image).is_err() {
            return Err(RuntimeError::invalid(
                "container_image",
                "must be pinned with an sha256 digest",
            ));
        }
        match &spec.identity {
            RuntimeIdentity::Unix {
                uid,
                gid,
                supplementary_groups,
            } if *uid > 0 && *gid > 0 && !supplementary_groups.contains(&0) => {}
            _ => {
                return Err(RuntimeError::invalid(
                    "identity",
                    "Kubernetes pods require a non-root UID and GID",
                ));
            }
        }
        if !spec.mounts.is_empty() {
            return Err(RuntimeError::Unsupported("Kubernetes host bind mounts"));
        }
        if !spec.published_ports.is_empty() && !self.config.is_port_forward_enabled {
            return Err(RuntimeError::Unsupported("Kubernetes published pod ports"));
        }
        match &spec.staged_workspace {
            Some(StagedWorkspaceInput::Directory { .. }) => {
                return Err(RuntimeError::Unsupported(
                    "Kubernetes requires a staged workspace bundle, not a host directory",
                ));
            }
            Some(StagedWorkspaceInput::Bundle { path, .. }) => {
                if let Ok(meta) = std::fs::metadata(path)
                    && meta.len() > self.config.workspace_secret_max_bytes as u64
                {
                    return Err(RuntimeError::invalid(
                        "staged_workspace",
                        "Git workspace bundle exceeds kubernetes.workspace_secret_max_bytes",
                    ));
                }
            }
            None => {}
        }
        for auth in &spec.auth_files {
            ensure_supported_auth_harness(auth.harness)?;
        }
        match spec.network {
            NetworkPolicy::Outbound => {}
            NetworkPolicy::Loopback => {
                return Err(RuntimeError::Unsupported(
                    "Kubernetes loopback-only network policy",
                ));
            }
            NetworkPolicy::None => {
                if !self.enforcer.is_verified() {
                    return Err(RuntimeError::Unsupported(
                        "Kubernetes unverified network isolation",
                    ));
                }
            }
            NetworkPolicy::Policy => {
                if !self.enforcer.is_verified() || spec.network_isolation.is_none() {
                    return Err(RuntimeError::Unsupported(
                        "Kubernetes network policy proxy enforcement requires verified NetworkPolicy",
                    ));
                }
            }
        }
        if spec.resource_limits.pids.is_some() {
            return Err(RuntimeError::Unsupported("Kubernetes per-pod PID limits"));
        }
        Ok(())
    }

    pub(super) async fn connect_stdio(
        &self,
        pod_name: &str,
        started_pod: &PodObject,
        params: ProcessParams,
    ) -> Result<Arc<KubernetesProcess>, RuntimeError> {
        // Short-lived pods (such as probes) may exit before attach; read /log directly.
        if matches!(
            inspect_pod_status(started_pod)?,
            ProcessInspection::Exited(_)
        ) {
            let log = self.client.open_pod_log(pod_name).await?;
            return Ok(KubernetesProcess::from_log_stream(params, log));
        }
        let token = self.client.read_bearer_token().await?;
        let attempt = tokio::time::timeout(
            self.config.startup_timeout,
            connect_attach(
                self.client.api_url(),
                self.client.tls_config(),
                self.client.namespace(),
                pod_name,
                token.expose_secret(),
            ),
        )
        .await
        .map_err(|_| RuntimeError::Timeout("connect Kubernetes attach stream"))??;
        match attempt {
            AttachAttempt::Connected(conn) => Ok(KubernetesProcess::from_attach(params, conn)),
            AttachAttempt::Unsupported => {
                let log = self.client.open_pod_log(pod_name).await?;
                Ok(KubernetesProcess::from_log_stream(params, log))
            }
            AttachAttempt::BadRequest => {
                let exited = match self.client.get_pod(pod_name).await? {
                    None => true,
                    Some(pod) => matches!(inspect_pod_status(&pod)?, ProcessInspection::Exited(_)),
                };
                if exited {
                    let log = self.client.open_pod_log(pod_name).await?;
                    Ok(KubernetesProcess::from_log_stream(params, log))
                } else {
                    Err(RuntimeError::Backend(
                        "Kubernetes attach rejected with HTTP 400".into(),
                    ))
                }
            }
        }
    }
}
