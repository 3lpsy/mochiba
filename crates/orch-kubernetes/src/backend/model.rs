use std::collections::BTreeMap;
use std::sync::Weak;

use orch_network::NetworkEnforcer as _;
use orch_runtime::{PtySession, RuntimeError, RuntimeProcessId};
use tokio::sync::Mutex;

use crate::KubernetesBackendConfig;
use crate::client::{K8sClient, PodObject};
#[cfg(test)]
use crate::config::ensure_api_url;
use crate::config::is_dns_label;
use crate::enforcer::KubernetesNetworkEnforcer;
use crate::manifests::is_owned_pod;
use crate::process::KubernetesProcess;

#[derive(Clone)]
pub(super) struct TrackedPod {
    pub process: Weak<KubernetesProcess>,
    pub pod_uid: String,
    pub secret_name: Option<String>,
    pub secret_uid: Option<String>,
    pub network_policy_name: Option<String>,
    pub network_policy_uid: Option<String>,
    pub workspace_secret_name: Option<String>,
    pub workspace_secret_uid: Option<String>,
}

/// Executes Gatehouse harness sessions as restricted per-session Kubernetes / k3s pods.
pub struct KubernetesBackend {
    pub(super) config: KubernetesBackendConfig,
    pub(super) client: K8sClient,
    pub(crate) enforcer: KubernetesNetworkEnforcer,
    pub(super) tracked: Mutex<BTreeMap<RuntimeProcessId, TrackedPod>>,
    pub(super) active_ptys: Mutex<BTreeMap<RuntimeProcessId, Vec<Weak<dyn PtySession>>>>,
}

impl KubernetesBackend {
    pub fn new(config: KubernetesBackendConfig) -> Result<Self, RuntimeError> {
        let api_url = config.ensure_valid()?;
        let client = K8sClient::new(
            api_url,
            config.namespace.clone(),
            config.token_file.clone(),
            &config.ca_file,
        )?;
        let enforcer = KubernetesNetworkEnforcer::new(
            client.clone(),
            config.is_network_policy_enforcement_enabled,
            config.destroy_timeout,
            config.poll_interval,
        );
        Ok(Self {
            config,
            client,
            enforcer,
            tracked: Mutex::new(BTreeMap::new()),
            active_ptys: Mutex::new(BTreeMap::new()),
        })
    }

    #[cfg(test)]
    pub(crate) fn new_insecure_for_test(
        config: KubernetesBackendConfig,
    ) -> Result<Self, RuntimeError> {
        let api_url = ensure_api_url(&config.api_url, false)?;
        config.ensure_common_fields()?;
        let client = K8sClient::new_insecure_for_test(
            api_url,
            config.namespace.clone(),
            config.token_file.clone(),
        )?;
        let enforcer = KubernetesNetworkEnforcer::new(
            client.clone(),
            config.is_network_policy_enforcement_enabled,
            config.destroy_timeout,
            config.poll_interval,
        );
        Ok(Self {
            config,
            client,
            enforcer,
            tracked: Mutex::new(BTreeMap::new()),
            active_ptys: Mutex::new(BTreeMap::new()),
        })
    }

    /// Probe `networking.k8s.io/v1` `NetworkPolicy` list and dry-run create RBAC before advertising isolation.
    pub async fn verify_network_isolation(&self) -> Result<bool, RuntimeError> {
        let status = self.enforcer.verify().await?;
        Ok(status.is_verified)
    }

    pub(super) fn process_id(&self, pod_name: &str) -> Result<RuntimeProcessId, RuntimeError> {
        RuntimeProcessId::parse(format!("k8s:{}/{pod_name}", self.config.namespace))
    }

    pub(super) fn derived_secret_name(pod_name: &str) -> Option<String> {
        pod_name
            .strip_prefix("gatehouse-")
            .map(|suffix| format!("gatehouse-sec-{suffix}"))
    }

    pub(super) fn derived_network_policy_name(pod_name: &str) -> Option<String> {
        pod_name
            .strip_prefix("gatehouse-")
            .map(|suffix| format!("gatehouse-np-{suffix}"))
    }

    pub(super) fn derived_workspace_secret_name(pod_name: &str) -> Option<String> {
        pod_name
            .strip_prefix("gatehouse-")
            .map(|suffix| format!("gatehouse-ws-{suffix}"))
    }

    pub(super) fn parse_process_id<'a>(
        &self,
        process_id: &'a RuntimeProcessId,
    ) -> Result<&'a str, RuntimeError> {
        let rest = process_id
            .as_str()
            .strip_prefix("k8s:")
            .ok_or_else(|| RuntimeError::invalid("process_id", "is not a Kubernetes process"))?;
        let Some((namespace, pod_name)) = rest.split_once('/') else {
            return Err(RuntimeError::invalid(
                "process_id",
                "missing Kubernetes namespace/pod separator",
            ));
        };
        if namespace != self.config.namespace {
            return Err(RuntimeError::invalid(
                "process_id",
                "does not belong to the configured Kubernetes namespace",
            ));
        }
        if !pod_name.starts_with("gatehouse-") || !is_dns_label(pod_name) {
            return Err(RuntimeError::invalid(
                "process_id",
                "has an invalid Kubernetes pod name",
            ));
        }
        Ok(pod_name)
    }

    /// Poll until the created pod leaves `Pending` or reaches a terminal phase.
    pub(super) async fn wait_until_started(
        &self,
        pod_name: &str,
        expected_uid: &str,
    ) -> Result<PodObject, RuntimeError> {
        let deadline = tokio::time::Instant::now() + self.config.startup_timeout;
        loop {
            let Some(pod) = self.client.get_pod(pod_name).await? else {
                return Err(RuntimeError::Backend(
                    "Kubernetes pod disappeared during startup".into(),
                ));
            };
            if pod.metadata.uid != expected_uid || !is_owned_pod(&pod.metadata.labels) {
                return Err(RuntimeError::Backend(
                    "Kubernetes pod identity changed during startup".into(),
                ));
            }
            if matches!(
                pod.status.phase.as_str(),
                "Running" | "Succeeded" | "Failed"
            ) {
                return Ok(pod);
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RuntimeError::Timeout("wait for Kubernetes pod startup"));
            }
            tokio::time::sleep((deadline - now).min(self.config.poll_interval)).await;
        }
    }
}
