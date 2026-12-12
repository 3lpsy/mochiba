use orch_runtime::{
    PersistedRuntimeIdentity, ProcessInspection, RuntimeError, RuntimeProcessId,
    RuntimeReconcileOutcome,
};

use super::model::KubernetesBackend;
use crate::client::inspect_pod_status;
use crate::manifests::{is_owned_pod, is_owned_secret};

/// Safely reap an orphaned pod strictly BEFORE removing its `NetworkPolicy` and Secrets.
pub(super) async fn reconcile_pod(
    backend: &KubernetesBackend,
    process_id: &RuntimeProcessId,
    identity: &PersistedRuntimeIdentity,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    identity.ensure_valid()?;
    let PersistedRuntimeIdentity::KubernetesPod {
        namespace,
        pod_name,
        pod_uid,
        secret_name,
        network_policy_name,
        workspace_secret_name,
    } = identity
    else {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "expected Kubernetes pod runtime identity",
        ));
    };
    let expected_id = format!("k8s:{namespace}/{pod_name}");
    if process_id.as_str() != expected_id {
        return Err(RuntimeError::invalid(
            "process_id",
            "does not match persisted Kubernetes pod identity",
        ));
    }
    if *namespace != backend.config.namespace {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "persisted pod namespace does not match configured namespace",
        ));
    }

    let Some(pod) = backend.client.get_pod(pod_name).await? else {
        cleanup_orphan_network_policy(backend, pod_name, network_policy_name.as_deref()).await?;
        cleanup_orphan_secret(backend, pod_name, secret_name.as_deref()).await?;
        cleanup_orphan_secret(backend, pod_name, workspace_secret_name.as_deref()).await?;
        return Ok(RuntimeReconcileOutcome::AlreadyExited);
    };

    // Never touch a pod whose ownership label or UID does not match (protects recycled names).
    if !is_owned_pod(&pod.metadata.labels) || pod.metadata.uid != *pod_uid {
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }

    let was_running = matches!(
        inspect_pod_status(&pod).unwrap_or(ProcessInspection::Running),
        ProcessInspection::Running
    );
    backend
        .client
        .delete_pod_verified(
            pod_name,
            Some(pod_uid),
            backend.config.destroy_timeout,
            backend.config.poll_interval,
        )
        .await?;
    // Delete NetworkPolicy and Secrets only AFTER pod disappearance is verified.
    cleanup_orphan_network_policy(backend, pod_name, network_policy_name.as_deref()).await?;
    cleanup_orphan_secret(backend, pod_name, secret_name.as_deref()).await?;
    cleanup_orphan_secret(backend, pod_name, workspace_secret_name.as_deref()).await?;

    if was_running {
        Ok(RuntimeReconcileOutcome::Terminated)
    } else {
        Ok(RuntimeReconcileOutcome::AlreadyExited)
    }
}

async fn cleanup_orphan_network_policy(
    backend: &KubernetesBackend,
    pod_name: &str,
    policy_name: Option<&str>,
) -> Result<(), RuntimeError> {
    let Some(policy_name) = policy_name else {
        return Ok(());
    };
    let Some(policy) = backend.client.get_network_policy(policy_name).await? else {
        return Ok(());
    };
    if !is_owned_secret(&policy.metadata.labels, pod_name) {
        return Ok(());
    }
    backend
        .client
        .delete_network_policy_verified(
            policy_name,
            pod_name,
            Some(&policy.metadata.uid),
            backend.config.destroy_timeout,
            backend.config.poll_interval,
        )
        .await
}

async fn cleanup_orphan_secret(
    backend: &KubernetesBackend,
    pod_name: &str,
    secret_name: Option<&str>,
) -> Result<(), RuntimeError> {
    let Some(secret_name) = secret_name else {
        return Ok(());
    };
    let Some(secret) = backend.client.get_secret(secret_name).await? else {
        return Ok(());
    };
    if !is_owned_secret(&secret.metadata.labels, pod_name) {
        return Ok(());
    }
    backend
        .client
        .delete_secret_verified(
            secret_name,
            pod_name,
            Some(&secret.metadata.uid),
            backend.config.destroy_timeout,
            backend.config.poll_interval,
        )
        .await
}
