use orch_runtime::{LaunchSpec, RuntimeError};
use serde_json::{Value, json};

use super::resources::{
    AUTH_INIT_CONTAINER_NAME, WORKSPACE_INIT_CONTAINER_NAME, auth_file_destination,
};

/// Build a locked-down init container that unpacks a verified Git bundle into `/workspace`.
pub(super) fn build_workspace_init_container(
    image: &str,
    uid: u32,
    gid: u32,
    resources: &Value,
    workspace_secret_name: Option<&str>,
    spec: &LaunchSpec,
) -> Option<Value> {
    workspace_secret_name?;
    let Some(orch_runtime::StagedWorkspaceInput::Bundle {
        commit,
        canonical_url,
        ..
    }) = &spec.staged_workspace
    else {
        return None;
    };
    let script = concat!(
        "set -eu; ",
        "git -c core.hooksPath=/dev/null -c protocol.file.allow=always clone ",
        "--no-checkout --no-hardlinks /run/gatehouse-workspace/repo.bundle /workspace; ",
        "git -C /workspace -c core.hooksPath=/dev/null checkout --force --detach \"$1\" --; ",
        "test \"$(git -C /workspace rev-parse HEAD)\" = \"$1\"; ",
        "git -C /workspace remote set-url origin -- \"$2\""
    );
    Some(json!({
        "name": WORKSPACE_INIT_CONTAINER_NAME,
        "image": image,
        "imagePullPolicy": "IfNotPresent",
        "command": ["/bin/sh", "-c", script, "_", commit, canonical_url],
        "resources": resources,
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "privileged": false,
            "readOnlyRootFilesystem": true,
            "runAsNonRoot": true,
            "runAsUser": uid,
            "runAsGroup": gid,
            "capabilities": { "drop": ["ALL"] },
            "seccompProfile": { "type": "RuntimeDefault" },
        },
        "volumeMounts": [
            { "name": "workspace-bundle", "mountPath": "/run/gatehouse-workspace", "readOnly": true },
            { "name": "workspace", "mountPath": "/workspace" },
            { "name": "tmp", "mountPath": "/tmp" },
        ],
    }))
}

/// Build an init container that stages native auth snapshots into writable non-root `/home/agent`.
pub(super) fn build_auth_init_container(
    image: &str,
    uid: u32,
    gid: u32,
    resources: &Value,
    spec: &LaunchSpec,
) -> Result<Option<Value>, RuntimeError> {
    if spec.auth_files.is_empty() {
        return Ok(None);
    }
    let mut commands = vec!["set -eu".to_owned(), "umask 077".to_owned()];
    for (index, auth) in spec.auth_files.iter().enumerate() {
        let (dir, file) = auth_file_destination(auth.harness)?;
        commands.push(format!("mkdir -p /home/agent/{dir}"));
        commands.push(format!("chmod 700 /home/agent/{dir}"));
        commands.push(format!(
            "cp /run/gatehouse-auth/auth_{index}.json /home/agent/{dir}/{file}"
        ));
        commands.push(format!("chmod 600 /home/agent/{dir}/{file}"));
    }
    Ok(Some(json!({
        "name": AUTH_INIT_CONTAINER_NAME,
        "image": image,
        "imagePullPolicy": "IfNotPresent",
        "command": ["/bin/sh", "-c", commands.join("; ")],
        "resources": resources,
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "privileged": false,
            "readOnlyRootFilesystem": true,
            "runAsNonRoot": true,
            "runAsUser": uid,
            "runAsGroup": gid,
            "capabilities": { "drop": ["ALL"] },
            "seccompProfile": { "type": "RuntimeDefault" },
        },
        "volumeMounts": [
            { "name": "auth", "mountPath": "/run/gatehouse-auth", "readOnly": true },
            { "name": "home", "mountPath": "/home/agent" },
        ],
    })))
}
