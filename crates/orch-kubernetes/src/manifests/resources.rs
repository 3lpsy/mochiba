use std::collections::BTreeMap;

use gatehouse_wire::HarnessKind;
use orch_runtime::{LaunchSpec, ResourceLimits, RuntimeError};
use serde_json::{Value, json};

use super::secret::secret_env_key;
use crate::KubernetesBackendConfig;

pub(crate) const CONTAINER_NAME: &str = "harness";
pub(crate) const AUTH_INIT_CONTAINER_NAME: &str = "stage-auth";
pub(crate) const WORKSPACE_INIT_CONTAINER_NAME: &str = "stage-workspace";
pub(crate) const MANAGED_BY_LABEL: &str = "app.kubernetes.io/managed-by";
pub(crate) const MANAGED_BY_VALUE: &str = "gatehouse";
pub(crate) const RUNTIME_LABEL: &str = "mochiba.dev/runtime";
pub(crate) const RUNTIME_VALUE: &str = "kubernetes";
pub(crate) const INSTANCE_LABEL: &str = "mochiba.dev/instance";
pub(crate) const POD_LABEL: &str = "mochiba.dev/pod";

const DEFAULT_MEMORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const DEFAULT_CPU_CORES: f64 = 2.0;
const AUTH_SECRET_MODE: u32 = 0o440;

pub(crate) fn is_owned_pod(labels: &BTreeMap<String, String>) -> bool {
    labels.get(MANAGED_BY_LABEL).map(String::as_str) == Some(MANAGED_BY_VALUE)
        && labels.get(RUNTIME_LABEL).map(String::as_str) == Some(RUNTIME_VALUE)
}

pub(crate) fn is_owned_secret(labels: &BTreeMap<String, String>, pod_name: &str) -> bool {
    is_owned_pod(labels) && labels.get(POD_LABEL).map(String::as_str) == Some(pod_name)
}

pub(super) fn build_env(
    spec: &LaunchSpec,
    secret_name: Option<&str>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut env = Vec::new();
    let mut secret_index = 0usize;
    for (name, value) in spec.environment.iter() {
        if value.is_secret() {
            let secret_name = secret_name.ok_or_else(|| {
                RuntimeError::Backend("secret environment requires a session secret".into())
            })?;
            env.push(json!({
                "name": name,
                "valueFrom": {
                    "secretKeyRef": {
                        "name": secret_name,
                        "key": secret_env_key(secret_index),
                    }
                }
            }));
            secret_index += 1;
        } else {
            env.push(json!({
                "name": name,
                "value": value.expose(),
            }));
        }
    }
    Ok(env)
}

pub(super) fn build_resources(
    defaults: &ResourceLimits,
    requested: &ResourceLimits,
    config: &KubernetesBackendConfig,
) -> Result<Value, RuntimeError> {
    let memory = requested
        .memory_bytes
        .or(defaults.memory_bytes)
        .unwrap_or(DEFAULT_MEMORY_BYTES);
    let cpu_cores = requested
        .cpu_cores
        .or(defaults.cpu_cores)
        .unwrap_or(DEFAULT_CPU_CORES);
    let cpu_millis = format_cpu_millis(cpu_cores)?;
    let limits = json!({
        "cpu": cpu_millis,
        "memory": memory.to_string(),
        "ephemeral-storage": config.ephemeral_storage_bytes.to_string(),
    });
    Ok(json!({
        "requests": limits,
        "limits": limits,
    }))
}

fn format_cpu_millis(cpu_cores: f64) -> Result<String, RuntimeError> {
    if !cpu_cores.is_finite() || cpu_cores <= 0.0 || cpu_cores > 1_024.0 {
        return Err(RuntimeError::invalid(
            "resource_limits.cpu_cores",
            "must be finite and between 0 and 1024",
        ));
    }
    let scaled = (cpu_cores * 1_000.0).round();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let millis = (scaled as u64).max(1);
    Ok(format!("{millis}m"))
}

pub(super) fn build_volumes(
    config: &KubernetesBackendConfig,
    secret_name: Option<&str>,
    workspace_secret_name: Option<&str>,
    spec: &LaunchSpec,
) -> Result<(Vec<Value>, Vec<Value>), RuntimeError> {
    let mut mounts = vec![
        json!({ "name": "workspace", "mountPath": "/workspace" }),
        json!({ "name": "home", "mountPath": "/home/agent" }),
        json!({ "name": "tmp", "mountPath": "/tmp" }),
    ];
    let mut volumes = vec![
        json!({
            "name": "workspace",
            "emptyDir": { "sizeLimit": config.ephemeral_storage_bytes.to_string() }
        }),
        json!({
            "name": "home",
            "emptyDir": { "sizeLimit": config.ephemeral_storage_bytes.to_string() }
        }),
        json!({
            "name": "tmp",
            "emptyDir": {
                "medium": "Memory",
                "sizeLimit": config.tmpfs_bytes.to_string(),
            }
        }),
    ];
    if !spec.auth_files.is_empty() {
        let secret_name = secret_name
            .ok_or_else(|| RuntimeError::Backend("auth files require a session secret".into()))?;
        let mut items = Vec::new();
        for (index, auth) in spec.auth_files.iter().enumerate() {
            ensure_supported_auth_harness(auth.harness)?;
            let key = format!("auth_{index}.json");
            items.push(json!({ "key": key, "path": key, "mode": AUTH_SECRET_MODE }));
        }
        // Group-readable (0o440) lets the non-root fsGroup init container copy into emptyDir.
        volumes.push(json!({
            "name": "auth",
            "secret": {
                "secretName": secret_name,
                "defaultMode": AUTH_SECRET_MODE,
                "items": items,
            }
        }));
    }
    if spec.mcp_ca_pem.is_some() || spec.proxy_ca_pem.is_some() {
        let secret_name = secret_name
            .ok_or_else(|| RuntimeError::Backend("CA bundle requires a session secret".into()))?;
        let mut items = Vec::new();
        if spec.mcp_ca_pem.is_some() {
            items.push(
                json!({ "key": "mcp_ca.pem", "path": "mcp-ca.pem", "mode": AUTH_SECRET_MODE }),
            );
        }
        if spec.proxy_ca_pem.is_some() {
            items.push(
                json!({ "key": "proxy_ca.pem", "path": "proxy-ca.pem", "mode": AUTH_SECRET_MODE }),
            );
        }
        // Single unified CA Secret mount at /var/run/mochiba avoids duplicate mountPath errors.
        mounts.push(json!({
            "name": "mochiba-ca",
            "mountPath": "/var/run/mochiba",
            "readOnly": true,
        }));
        volumes.push(json!({
            "name": "mochiba-ca",
            "secret": {
                "secretName": secret_name,
                "defaultMode": AUTH_SECRET_MODE,
                "items": items,
            }
        }));
    }
    if let Some(ws_secret) = workspace_secret_name {
        volumes.push(json!({
            "name": "workspace-bundle",
            "secret": {
                "secretName": ws_secret,
                "defaultMode": AUTH_SECRET_MODE,
                "items": [{ "key": "repo.bundle", "path": "repo.bundle", "mode": AUTH_SECRET_MODE }],
            }
        }));
    }
    Ok((mounts, volumes))
}

pub(crate) fn ensure_supported_auth_harness(harness: HarnessKind) -> Result<(), RuntimeError> {
    auth_file_destination(harness).map(|_| ())
}

pub(super) fn auth_file_destination(
    harness: HarnessKind,
) -> Result<(&'static str, &'static str), RuntimeError> {
    match harness {
        HarnessKind::Claude => Ok((".claude", ".credentials.json")),
        HarnessKind::Codex => Ok((".codex", "auth.json")),
        HarnessKind::OpenCode | HarnessKind::Antigravity | HarnessKind::Acp => Err(
            RuntimeError::Unsupported("Kubernetes native auth file for this harness"),
        ),
    }
}
