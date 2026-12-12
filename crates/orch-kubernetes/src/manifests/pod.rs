use orch_runtime::{LaunchSpec, RuntimeError, RuntimeIdentity};
use serde_json::{Map, Value, json};

use super::init_containers::{build_auth_init_container, build_workspace_init_container};
use super::resources::{
    CONTAINER_NAME, INSTANCE_LABEL, MANAGED_BY_LABEL, MANAGED_BY_VALUE, RUNTIME_LABEL,
    RUNTIME_VALUE, build_env, build_resources, build_volumes,
};
use crate::KubernetesBackendConfig;

/// Build a restricted, non-root, digest-pinned `v1/Pod` manifest for one harness session.
#[allow(clippy::too_many_lines)]
pub(crate) fn build_pod(
    config: &KubernetesBackendConfig,
    pod_name: &str,
    instance_id: &str,
    secret_name: Option<&str>,
    workspace_secret_name: Option<&str>,
    spec: &LaunchSpec,
) -> Result<Value, RuntimeError> {
    let image = spec
        .container_image
        .as_deref()
        .or(config.default_image.as_deref())
        .ok_or_else(|| RuntimeError::invalid("container_image", "is required"))?;
    let RuntimeIdentity::Unix {
        uid,
        gid,
        supplementary_groups,
    } = &spec.identity
    else {
        return Err(RuntimeError::invalid(
            "identity",
            "Kubernetes pods require a non-root UID and GID",
        ));
    };
    let resources = build_resources(&config.default_limits, &spec.resource_limits, config)?;
    let (volume_mounts, volumes) = build_volumes(config, secret_name, workspace_secret_name, spec)?;
    let mut init_containers = Vec::new();
    if let Some(ws_init) =
        build_workspace_init_container(image, *uid, *gid, &resources, workspace_secret_name, spec)
    {
        init_containers.push(ws_init);
    }
    if let Some(auth_init) = build_auth_init_container(image, *uid, *gid, &resources, spec)? {
        init_containers.push(auth_init);
    }
    let container = build_container(
        image,
        secret_name,
        spec,
        *uid,
        *gid,
        resources,
        volume_mounts,
    )?;
    let mut pod_security = json!({
        "runAsNonRoot": true,
        "runAsUser": uid,
        "runAsGroup": gid,
        "fsGroup": gid,
        "seccompProfile": { "type": "RuntimeDefault" },
    });
    if !supplementary_groups.is_empty() {
        pod_security["supplementalGroups"] = json!(supplementary_groups);
    }

    let mut pod_spec = Map::new();
    pod_spec.insert("restartPolicy".into(), json!("Never"));
    pod_spec.insert("automountServiceAccountToken".into(), json!(false));
    pod_spec.insert("enableServiceLinks".into(), json!(false));
    pod_spec.insert("hostNetwork".into(), json!(false));
    pod_spec.insert("hostPID".into(), json!(false));
    pod_spec.insert("hostIPC".into(), json!(false));
    pod_spec.insert(
        "terminationGracePeriodSeconds".into(),
        json!(config.termination_grace_seconds),
    );
    if let Some(deadline) = config.active_deadline_seconds {
        pod_spec.insert("activeDeadlineSeconds".into(), json!(deadline));
    }
    if let Some(runtime_class) = &config.runtime_class_name {
        pod_spec.insert("runtimeClassName".into(), json!(runtime_class));
    }
    if let Some(sa) = &config.service_account_name {
        pod_spec.insert("serviceAccountName".into(), json!(sa));
    }
    pod_spec.insert("dnsPolicy".into(), json!(config.dns_policy.as_k8s_str()));
    if !config.dns_nameservers.is_empty() || !config.dns_searches.is_empty() {
        let mut dns_config = Map::new();
        if !config.dns_nameservers.is_empty() {
            dns_config.insert("nameservers".into(), json!(config.dns_nameservers));
        }
        if !config.dns_searches.is_empty() {
            dns_config.insert("searches".into(), json!(config.dns_searches));
        }
        pod_spec.insert("dnsConfig".into(), Value::Object(dns_config));
    }
    if !config.image_pull_secrets.is_empty() {
        let secrets = config
            .image_pull_secrets
            .iter()
            .map(|name| json!({ "name": name }))
            .collect();
        pod_spec.insert("imagePullSecrets".into(), Value::Array(secrets));
    }
    pod_spec.insert("securityContext".into(), pod_security);
    if !init_containers.is_empty() {
        pod_spec.insert("initContainers".into(), Value::Array(init_containers));
    }
    pod_spec.insert("containers".into(), Value::Array(vec![container]));
    pod_spec.insert("volumes".into(), Value::Array(volumes));

    Ok(json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {
            "name": pod_name,
            "namespace": config.namespace,
            "labels": {
                MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                RUNTIME_LABEL: RUNTIME_VALUE,
                INSTANCE_LABEL: instance_id,
            },
        },
        "spec": Value::Object(pod_spec),
    }))
}

fn build_container(
    image: &str,
    secret_name: Option<&str>,
    spec: &LaunchSpec,
    uid: u32,
    gid: u32,
    resources: Value,
    volume_mounts: Vec<Value>,
) -> Result<Value, RuntimeError> {
    let working_dir = spec
        .working_directory
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("working_directory", "must be valid UTF-8"))?;
    let env = build_env(spec, secret_name)?;

    let mut container = Map::new();
    container.insert("name".into(), json!(CONTAINER_NAME));
    container.insert("image".into(), json!(image));
    container.insert("imagePullPolicy".into(), json!("IfNotPresent"));
    container.insert("command".into(), json!([spec.executable]));
    if !spec.arguments.is_empty() {
        container.insert("args".into(), json!(spec.arguments));
    }
    container.insert("workingDir".into(), json!(working_dir));
    container.insert("stdin".into(), json!(true));
    container.insert("stdinOnce".into(), json!(true));
    container.insert("tty".into(), json!(false));
    if !env.is_empty() {
        container.insert("env".into(), Value::Array(env));
    }
    container.insert("resources".into(), resources);
    container.insert(
        "securityContext".into(),
        json!({
            "allowPrivilegeEscalation": false,
            "privileged": false,
            "readOnlyRootFilesystem": true,
            "runAsNonRoot": true,
            "runAsUser": uid,
            "runAsGroup": gid,
            "capabilities": { "drop": ["ALL"] },
            "seccompProfile": { "type": "RuntimeDefault" },
        }),
    );
    container.insert("volumeMounts".into(), Value::Array(volume_mounts));
    Ok(Value::Object(container))
}
