use std::fmt::Write as _;
use std::sync::Arc;

use orch_network::EnforcementTarget;
use orch_runtime::{
    ExecutionBackend as _, LaunchSpec, NetworkPolicy, RunningProcess, RuntimeError,
    StagedWorkspaceInput,
};
use ring::digest::{SHA256, digest};
use tokio::io::AsyncReadExt as _;
use uuid::Uuid;

use super::cleanup::SpawnCleanupGuard;
use super::model::{KubernetesBackend, TrackedPod};
use crate::manifests::{
    build_pod, build_secret, build_workspace_secret, is_secret_payload_present,
};
use crate::process::{PortForwardManager, ProcessParams};

struct CreatedResources {
    pod_name: String,
    pod_uid: Option<String>,
    secret_name: Option<String>,
    secret_uid: Option<String>,
    network_policy_name: Option<String>,
    network_policy_uid: Option<String>,
    workspace_secret_name: Option<String>,
    workspace_secret_uid: Option<String>,
}

impl KubernetesBackend {
    pub(super) async fn spawn_pod(
        &self,
        spec: LaunchSpec,
    ) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        let instance = Uuid::now_v7();
        let short = instance.simple().to_string();
        let pod_name = format!("gatehouse-{short}");
        let instance_label = instance.to_string();
        let secret_name =
            is_secret_payload_present(&spec).then(|| format!("gatehouse-sec-{short}"));
        let network_policy_name =
            matches!(spec.network, NetworkPolicy::Policy | NetworkPolicy::None)
                .then(|| format!("gatehouse-np-{short}"));
        let workspace_secret_name = matches!(
            spec.staged_workspace,
            Some(StagedWorkspaceInput::Bundle { .. })
        )
        .then(|| format!("gatehouse-ws-{short}"));

        let mut cancel_guard = SpawnCleanupGuard {
            client: self.client.clone(),
            pod_name: pod_name.clone(),
            secret_name: secret_name.clone(),
            network_policy_name: network_policy_name.clone(),
            workspace_secret_name: workspace_secret_name.clone(),
            timeout: self.config.destroy_timeout,
            poll_interval: self.config.poll_interval,
            is_armed: true,
        };
        let mut res = CreatedResources {
            pod_name: pod_name.clone(),
            pod_uid: None,
            secret_name,
            secret_uid: None,
            network_policy_name,
            network_policy_uid: None,
            workspace_secret_name,
            workspace_secret_uid: None,
        };

        let result = self
            .provision_and_attach(&mut res, &instance_label, &spec)
            .await;
        if result.is_err() {
            let _ = self
                .cleanup_resources(
                    &res.pod_name,
                    res.pod_uid.as_deref(),
                    res.secret_name.as_deref(),
                    res.secret_uid.as_deref(),
                    res.network_policy_name.as_deref(),
                    res.network_policy_uid.as_deref(),
                    res.workspace_secret_name.as_deref(),
                    res.workspace_secret_uid.as_deref(),
                )
                .await;
        }
        cancel_guard.is_armed = false;
        result
    }

    async fn provision_and_attach(
        &self,
        res: &mut CreatedResources,
        instance_label: &str,
        spec: &LaunchSpec,
    ) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        // Create NetworkPolicy strictly BEFORE Pod creation so pod traffic is never unfiltered.
        res.network_policy_uid = self
            .create_session_network_policy(
                res.network_policy_name.as_deref(),
                &res.pod_name,
                instance_label,
                spec,
            )
            .await?;
        res.secret_uid = self
            .create_session_secret(
                res.secret_name.as_deref(),
                &res.pod_name,
                instance_label,
                spec,
            )
            .await?;
        res.workspace_secret_uid = self
            .create_workspace_secret(
                res.workspace_secret_name.as_deref(),
                &res.pod_name,
                instance_label,
                spec,
            )
            .await?;
        let pod_uid = self
            .create_session_pod(
                &res.pod_name,
                instance_label,
                res.secret_name.as_deref(),
                res.workspace_secret_name.as_deref(),
                spec,
            )
            .await?;
        res.pod_uid = Some(pod_uid.clone());

        let started_pod = self.wait_until_started(&res.pod_name, &pod_uid).await?;
        let id = self.process_id(&res.pod_name)?;
        let (endpoints, port_forward) = if spec.published_ports.is_empty() {
            (Vec::new(), None)
        } else {
            let manager = PortForwardManager::start(
                self.client.clone(),
                res.pod_name.clone(),
                &spec.published_ports,
            )
            .await?;
            let endpoints = manager.endpoints.clone();
            (endpoints, Some(manager))
        };
        let params = ProcessParams {
            id: id.clone(),
            namespace: self.config.namespace.clone(),
            pod_name: res.pod_name.clone(),
            pod_uid: pod_uid.clone(),
            secret_name: res.secret_name.clone(),
            network_policy_name: res.network_policy_name.clone(),
            workspace_secret_name: res.workspace_secret_name.clone(),
            endpoints,
            port_forward,
            client: self.client.clone(),
            termination_grace_seconds: self.config.termination_grace_seconds,
            poll_interval: self.config.poll_interval,
        };
        let process = self
            .connect_stdio(&res.pod_name, &started_pod, params)
            .await?;
        self.tracked.lock().await.insert(
            id,
            TrackedPod {
                process: Arc::downgrade(&process),
                pod_uid,
                secret_name: res.secret_name.clone(),
                secret_uid: res.secret_uid.clone(),
                network_policy_name: res.network_policy_name.clone(),
                network_policy_uid: res.network_policy_uid.clone(),
                workspace_secret_name: res.workspace_secret_name.clone(),
                workspace_secret_uid: res.workspace_secret_uid.clone(),
            },
        );
        Ok(process as Arc<dyn RunningProcess>)
    }

    async fn create_session_network_policy(
        &self,
        policy_name: Option<&str>,
        pod_name: &str,
        instance_label: &str,
        spec: &LaunchSpec,
    ) -> Result<Option<String>, RuntimeError> {
        let Some(policy_name) = policy_name else {
            return Ok(None);
        };
        let uid = match spec.network {
            NetworkPolicy::None => {
                self.enforcer
                    .apply_zero_egress(policy_name, pod_name, instance_label)
                    .await?
            }
            NetworkPolicy::Policy => {
                let mut iso = spec
                    .network_isolation
                    .clone()
                    .ok_or(RuntimeError::Unsupported("missing network isolation spec"))?;
                iso.is_cluster_dns_allowed =
                    iso.is_cluster_dns_allowed && self.config.is_network_policy_cluster_dns_allowed;
                let target = EnforcementTarget::KubernetesPod {
                    namespace: self.config.namespace.clone(),
                    pod_name: pod_name.to_owned(),
                    instance_label: instance_label.to_owned(),
                    policy_name: policy_name.to_owned(),
                };
                let (_, uid) = self.enforcer.apply_with_uid(&target, &iso).await?;
                uid
            }
            _ => return Ok(None),
        };
        Ok(Some(uid))
    }

    async fn create_session_secret(
        &self,
        secret_name: Option<&str>,
        pod_name: &str,
        instance_label: &str,
        spec: &LaunchSpec,
    ) -> Result<Option<String>, RuntimeError> {
        let Some(name) = secret_name else {
            return Ok(None);
        };
        let manifest = build_secret(&self.config.namespace, name, pod_name, instance_label, spec);
        let created = self.client.create_secret(&manifest).await?;
        Ok(Some(created.metadata.uid))
    }

    async fn create_workspace_secret(
        &self,
        secret_name: Option<&str>,
        pod_name: &str,
        instance_label: &str,
        spec: &LaunchSpec,
    ) -> Result<Option<String>, RuntimeError> {
        let Some(name) = secret_name else {
            return Ok(None);
        };
        let Some(StagedWorkspaceInput::Bundle { path, sha256, .. }) = &spec.staged_workspace else {
            return Ok(None);
        };
        let max_bytes = self.config.workspace_secret_max_bytes;
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|error| RuntimeError::io("open staged workspace bundle", error))?;
        let mut bytes = Vec::new();
        file.take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|error| RuntimeError::io("read staged workspace bundle", error))?;
        if bytes.len() > max_bytes {
            return Err(RuntimeError::invalid(
                "staged_workspace",
                "Git workspace bundle exceeds kubernetes.workspace_secret_max_bytes",
            ));
        }
        let actual_sha256 = sha256_hex(&bytes);
        if actual_sha256 != *sha256 {
            return Err(RuntimeError::invalid(
                "staged_workspace.sha256",
                "staged Git workspace bundle digest mismatch",
            ));
        }
        let manifest = build_workspace_secret(
            &self.config.namespace,
            name,
            pod_name,
            instance_label,
            &bytes,
        );
        let created = self.client.create_secret(&manifest).await?;
        Ok(Some(created.metadata.uid))
    }

    async fn create_session_pod(
        &self,
        pod_name: &str,
        instance_label: &str,
        secret_name: Option<&str>,
        workspace_secret_name: Option<&str>,
        spec: &LaunchSpec,
    ) -> Result<String, RuntimeError> {
        let manifest = build_pod(
            &self.config,
            pod_name,
            instance_label,
            secret_name,
            workspace_secret_name,
            spec,
        )?;
        let created = self.client.create_pod(&manifest).await?;
        Ok(created.metadata.uid)
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let hash = digest(&SHA256, bytes);
    let mut out = String::with_capacity(hash.as_ref().len() * 2);
    for byte in hash.as_ref() {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
