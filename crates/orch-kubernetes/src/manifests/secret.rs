use orch_runtime::LaunchSpec;
use serde_json::{Map, Value, json};

use super::resources::{
    INSTANCE_LABEL, MANAGED_BY_LABEL, MANAGED_BY_VALUE, POD_LABEL, RUNTIME_LABEL, RUNTIME_VALUE,
};

pub(crate) fn is_secret_payload_present(spec: &LaunchSpec) -> bool {
    spec.environment.iter().any(|(_, value)| value.is_secret())
        || !spec.auth_files.is_empty()
        || spec.mcp_ca_pem.is_some()
        || spec.proxy_ca_pem.is_some()
}

/// Use compact indexed keys so 256-byte env names never exceed Kubernetes' 253-byte Secret key limit.
pub(crate) fn secret_env_key(index: usize) -> String {
    format!("env_{index}")
}

/// Build an immutable `v1/Secret` carrying secret env values, optional native auth snapshots, and CA bundles.
pub(crate) fn build_secret(
    namespace: &str,
    secret_name: &str,
    pod_name: &str,
    instance_id: &str,
    spec: &LaunchSpec,
) -> Value {
    let mut string_data = Map::new();
    let mut secret_index = 0usize;
    for (_, value) in spec.environment.iter() {
        if value.is_secret() {
            string_data.insert(
                secret_env_key(secret_index),
                Value::String(value.expose().to_owned()),
            );
            secret_index += 1;
        }
    }
    for (index, auth) in spec.auth_files.iter().enumerate() {
        string_data.insert(
            format!("auth_{index}.json"),
            Value::String(auth.content.expose_secret().to_owned()),
        );
    }
    if let Some(ca_pem) = &spec.mcp_ca_pem {
        string_data.insert("mcp_ca.pem".into(), Value::String(ca_pem.clone()));
    }
    if let Some(ca_pem) = &spec.proxy_ca_pem {
        string_data.insert("proxy_ca.pem".into(), Value::String(ca_pem.clone()));
    }
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "immutable": true,
        "metadata": {
            "name": secret_name,
            "namespace": namespace,
            "labels": {
                MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                RUNTIME_LABEL: RUNTIME_VALUE,
                INSTANCE_LABEL: instance_id,
                POD_LABEL: pod_name,
            },
        },
        "stringData": string_data,
    })
}

/// Build an immutable `v1/Secret` carrying a verified Git bundle for workspace init staging.
pub(crate) fn build_workspace_secret(
    namespace: &str,
    secret_name: &str,
    pod_name: &str,
    instance_id: &str,
    bundle_bytes: &[u8],
) -> Value {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bundle_bytes);
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "immutable": true,
        "metadata": {
            "name": secret_name,
            "namespace": namespace,
            "labels": {
                MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                RUNTIME_LABEL: RUNTIME_VALUE,
                INSTANCE_LABEL: instance_id,
                POD_LABEL: pod_name,
            },
        },
        "data": {
            "repo.bundle": encoded,
        },
    })
}
