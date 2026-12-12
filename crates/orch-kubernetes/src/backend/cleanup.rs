use std::time::Duration;

use orch_runtime::RuntimeError;

use super::model::KubernetesBackend;
use crate::client::K8sClient;

impl KubernetesBackend {
    /// Delete the Pod and wait for disappearance BEFORE removing its `NetworkPolicy` and Secrets.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn cleanup_resources(
        &self,
        pod_name: &str,
        pod_uid: Option<&str>,
        secret_name: Option<&str>,
        secret_uid: Option<&str>,
        network_policy_name: Option<&str>,
        network_policy_uid: Option<&str>,
        workspace_secret_name: Option<&str>,
        workspace_secret_uid: Option<&str>,
    ) -> Result<(), RuntimeError> {
        let pod_result = self
            .client
            .delete_pod_verified(
                pod_name,
                pod_uid,
                self.config.destroy_timeout,
                self.config.poll_interval,
            )
            .await;
        // Only remove NetworkPolicy once pod deletion finishes to prevent termination egress leaks.
        let np_result = if pod_result.is_ok()
            && let Some(policy) = network_policy_name
        {
            self.client
                .delete_network_policy_verified(
                    policy,
                    pod_name,
                    network_policy_uid,
                    self.config.destroy_timeout,
                    self.config.poll_interval,
                )
                .await
        } else {
            Ok(())
        };
        let secret_result = if let Some(secret) = secret_name {
            self.client
                .delete_secret_verified(
                    secret,
                    pod_name,
                    secret_uid,
                    self.config.destroy_timeout,
                    self.config.poll_interval,
                )
                .await
        } else {
            Ok(())
        };
        let ws_result = if let Some(ws_secret) = workspace_secret_name {
            self.client
                .delete_secret_verified(
                    ws_secret,
                    pod_name,
                    workspace_secret_uid,
                    self.config.destroy_timeout,
                    self.config.poll_interval,
                )
                .await
        } else {
            Ok(())
        };
        pod_result.and(np_result).and(secret_result).and(ws_result)
    }
}

pub(super) struct SpawnCleanupGuard {
    pub client: K8sClient,
    pub pod_name: String,
    pub secret_name: Option<String>,
    pub network_policy_name: Option<String>,
    pub workspace_secret_name: Option<String>,
    pub timeout: Duration,
    pub poll_interval: Duration,
    pub is_armed: bool,
}

impl Drop for SpawnCleanupGuard {
    fn drop(&mut self) {
        if !self.is_armed {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let client = self.client.clone();
        let pod_name = self.pod_name.clone();
        let secret_name = self.secret_name.clone();
        let network_policy_name = self.network_policy_name.clone();
        let workspace_secret_name = self.workspace_secret_name.clone();
        let timeout = self.timeout;
        let poll_interval = self.poll_interval;
        handle.spawn(async move {
            let pod_ok = client
                .delete_pod_verified(&pod_name, None, timeout, poll_interval)
                .await
                .is_ok();
            if pod_ok && let Some(policy) = network_policy_name {
                let _ = client
                    .delete_network_policy_verified(
                        &policy,
                        &pod_name,
                        None,
                        timeout,
                        poll_interval,
                    )
                    .await;
            }
            if let Some(secret) = secret_name {
                let _ = client
                    .delete_secret_verified(&secret, &pod_name, None, timeout, poll_interval)
                    .await;
            }
            if let Some(ws_secret) = workspace_secret_name {
                let _ = client
                    .delete_secret_verified(&ws_secret, &pod_name, None, timeout, poll_interval)
                    .await;
            }
        });
    }
}
