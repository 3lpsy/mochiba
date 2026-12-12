use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use orch_network::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus, NetworkEnforcer};
use orch_runtime::{NetworkIsolationSpec, RuntimeError};

use crate::client::K8sClient;
use crate::manifests::{build_network_policy, build_probe_network_policy};

/// Kubernetes `networking.k8s.io/v1` `NetworkPolicy` enforcer gated by operator CNI attestation and RBAC probes.
pub(crate) struct KubernetesNetworkEnforcer {
    client: K8sClient,
    is_enforcement_attested: bool,
    destroy_timeout: Duration,
    poll_interval: Duration,
    verified: AtomicBool,
}

impl KubernetesNetworkEnforcer {
    pub(crate) fn new(
        client: K8sClient,
        is_enforcement_attested: bool,
        destroy_timeout: Duration,
        poll_interval: Duration,
    ) -> Self {
        Self {
            client,
            is_enforcement_attested,
            destroy_timeout,
            poll_interval,
            verified: AtomicBool::new(false),
        }
    }

    /// Create a zero-egress `NetworkPolicy` for `NetworkPolicy::None` pods when verified.
    pub(crate) async fn apply_zero_egress(
        &self,
        policy_name: &str,
        pod_name: &str,
        instance_label: &str,
    ) -> Result<String, RuntimeError> {
        if !self.is_verified() {
            return Err(RuntimeError::Unsupported(
                "Kubernetes NetworkPolicy enforcement is not verified",
            ));
        }
        let manifest = build_network_policy(
            self.client.namespace(),
            policy_name,
            pod_name,
            instance_label,
            None,
        );
        let created = self.client.create_network_policy(&manifest).await?;
        Ok(created.metadata.uid)
    }

    pub(crate) async fn apply_with_uid(
        &self,
        target: &EnforcementTarget,
        isolation: &NetworkIsolationSpec,
    ) -> Result<(String, String), RuntimeError> {
        isolation.ensure_valid()?;
        if !self.is_verified() {
            return Err(RuntimeError::Unsupported(
                "Kubernetes NetworkPolicy enforcement is not verified",
            ));
        }
        let EnforcementTarget::KubernetesPod {
            namespace,
            pod_name,
            instance_label,
            policy_name,
        } = target
        else {
            return Err(RuntimeError::Unsupported(
                "Kubernetes enforcer only targets Kubernetes pods",
            ));
        };
        if namespace != self.client.namespace() {
            return Err(RuntimeError::invalid(
                "kubernetes.namespace",
                "NetworkPolicy target namespace does not match backend namespace",
            ));
        }
        let manifest = build_network_policy(
            namespace,
            policy_name,
            pod_name,
            instance_label,
            Some(isolation),
        );
        let created = self.client.create_network_policy(&manifest).await?;
        Ok((policy_name.clone(), created.metadata.uid))
    }
}

#[async_trait]
impl NetworkEnforcer for KubernetesNetworkEnforcer {
    async fn verify(&self) -> Result<EnforcerStatus, RuntimeError> {
        if !self.is_enforcement_attested {
            self.verified.store(false, Ordering::SeqCst);
            return Ok(EnforcerStatus {
                is_verified: false,
                backend: "kubernetes".to_owned(),
                detail: "kubernetes.network_policy_enforcement is disabled".to_owned(),
            });
        }
        if let Err(error) = self.client.probe_network_policy_list().await {
            self.verified.store(false, Ordering::SeqCst);
            return Ok(EnforcerStatus {
                is_verified: false,
                backend: "kubernetes".to_owned(),
                detail: error.to_string(),
            });
        }
        let probe = build_probe_network_policy(self.client.namespace());
        if let Err(error) = self
            .client
            .probe_network_policy_dry_run_create(&probe)
            .await
        {
            self.verified.store(false, Ordering::SeqCst);
            return Ok(EnforcerStatus {
                is_verified: false,
                backend: "kubernetes".to_owned(),
                detail: error.to_string(),
            });
        }
        self.verified.store(true, Ordering::SeqCst);
        Ok(EnforcerStatus {
            is_verified: true,
            backend: "kubernetes".to_owned(),
            detail: "Kubernetes NetworkPolicy RBAC and API verified".to_owned(),
        })
    }

    fn is_verified(&self) -> bool {
        self.verified.load(Ordering::SeqCst)
    }

    async fn apply(
        &self,
        target: &EnforcementTarget,
        isolation: &NetworkIsolationSpec,
    ) -> Result<AppliedRuleHandle, RuntimeError> {
        let (policy_name, _) = self.apply_with_uid(target, isolation).await?;
        Ok(AppliedRuleHandle {
            handle_id: policy_name,
        })
    }

    async fn remove(&self, handle_id: &str) -> Result<(), RuntimeError> {
        if !handle_id.starts_with("gatehouse-") || !crate::config::is_dns_label(handle_id) {
            return Err(RuntimeError::invalid(
                "network_policy_name",
                "must be a valid gatehouse- Kubernetes DNS label",
            ));
        }
        let Some(policy) = self.client.get_network_policy(handle_id).await? else {
            return Ok(());
        };
        let pod_name = policy
            .metadata
            .labels
            .get(crate::manifests::POD_LABEL)
            .cloned()
            .ok_or_else(|| {
                RuntimeError::Backend("NetworkPolicy missing Gatehouse pod label".into())
            })?;
        self.client
            .delete_network_policy_verified(
                handle_id,
                &pod_name,
                Some(&policy.metadata.uid),
                self.destroy_timeout,
                self.poll_interval,
            )
            .await
    }
}
