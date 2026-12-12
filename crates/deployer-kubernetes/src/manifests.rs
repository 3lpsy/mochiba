use crate::KubernetesConfig;
use deployer::Bootstrap;
use serde_json::{Map, Value, json};
use uuid::Uuid;

pub(super) const LEASE: &str = "mochiba.dev/lease";
pub(super) const MANAGED_BY: &str = "mochiba.dev/managed-by";
pub(super) const MANAGED_BY_VALUE: &str = "gatehouse";

fn metadata(id: Uuid) -> Value {
    json!({
        "name": Bootstrap::machine_name(id),
        "labels": {
            LEASE: id,
            MANAGED_BY: MANAGED_BY_VALUE,
        }
    })
}

pub(super) fn secret(id: Uuid, bootstrap: &Bootstrap) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "immutable": true,
        "metadata": metadata(id),
        "stringData": {
            "token": bootstrap.token,
            "ca.pem": bootstrap.server_ca,
            "worker.toml": bootstrap.orchestrator_config,
        }
    })
}

pub(super) fn pod(config: &KubernetesConfig, id: Uuid, bootstrap: &Bootstrap) -> Value {
    let name = Bootstrap::machine_name(id);
    let security = json!({"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,"capabilities":{"drop":["ALL"]}});
    let mut limits = Map::new();
    limits.insert("cpu".into(), json!(format!("{}m", config.cpu_millis)));
    limits.insert("memory".into(), json!(format!("{}Mi", config.memory_mib)));
    if let Some(ephemeral) = config.ephemeral_storage_mib {
        limits.insert("ephemeral-storage".into(), json!(format!("{ephemeral}Mi")));
    }
    let limits = Value::Object(limits);
    let resources = json!({"requests": limits, "limits": limits});
    let init = "set -eu; umask 077; mkdir -p /stage/state/workspaces /stage/state/sessions; chmod 700 /stage/state /stage/state/sessions; cp /seed/token /stage/state/token; chmod 600 /stage/state/token; cp /seed/ca.pem /seed/worker.toml /stage/state/";
    let start = "set -eu; gatehouse orchestrator enroll --endpoint \"$1\" --server-ca /var/lib/mochiba/ca.pem --bootstrap-token-file /var/lib/mochiba/token --machine-name \"$2\" --identity-dir /var/lib/mochiba/identity; rm /var/lib/mochiba/token; exec gatehouse orchestrator daemon --identity-dir /var/lib/mochiba/identity";

    let mut spec = json!({
        "restartPolicy": "Never",
        "automountServiceAccountToken": config.automount_service_account_token.unwrap_or(false),
        "enableServiceLinks": false,
        "securityContext": {"runAsNonRoot": true, "runAsUser": 10001, "runAsGroup": 10001, "fsGroup": 10001, "seccompProfile": {"type": "RuntimeDefault"}},
        "initContainers": [{"name": "bootstrap", "image": config.image, "command": ["/bin/sh", "-c", init], "resources": resources,
            "securityContext": security, "volumeMounts": [{"name": "seed", "mountPath": "/seed", "readOnly": true}, {"name": "worker", "mountPath": "/stage"}]}],
        "containers": [{"name": "worker", "image": config.image, "command": ["/bin/sh", "-c", start, "worker", &bootstrap.endpoint, name],
            "securityContext": security, "resources": resources, "env": [{"name": "GATEHOUSE_ORCH_CONFIG", "value": "/var/lib/mochiba/worker.toml"}],
            "volumeMounts": [{"name": "worker", "mountPath": "/var/lib/mochiba", "subPath": "state"}, {"name": "tmp", "mountPath": "/tmp"}]}],
        "volumes": [{"name": "worker", "emptyDir": {}}, {"name": "tmp", "emptyDir": {}}, {"name": "seed", "secret": {"secretName": name, "defaultMode": 288}}]
    });

    if let Some(spec_obj) = spec.as_object_mut() {
        if let Some(account) = &config.service_account {
            spec_obj.insert("serviceAccountName".into(), json!(account));
        }
        if let Some(runtime_class) = &config.runtime_class_name {
            spec_obj.insert("runtimeClassName".into(), json!(runtime_class));
        }
        if !config.image_pull_secrets.is_empty() {
            let pull_secrets: Vec<Value> = config
                .image_pull_secrets
                .iter()
                .map(|secret_name| json!({"name": secret_name}))
                .collect();
            spec_obj.insert("imagePullSecrets".into(), Value::Array(pull_secrets));
        }
    }

    json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": metadata(id),
        "spec": spec,
    })
}
