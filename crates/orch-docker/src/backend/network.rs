use std::sync::atomic::Ordering;

use orch_network::{EnforcementTarget, NetworkEnforcer};
use orch_runtime::{BackendKind, NetworkIsolationSpec, RuntimeError};

use super::model::DockerBackend;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IsolatedNetworkState {
    pub network_name: String,
    pub bridge_name: String,
    pub firewall_handle: String,
}

/// Verify packet firewall support and reject rootless/remote Podman engines fail-closed.
pub(super) async fn verify_isolation(backend: &DockerBackend) -> Result<bool, RuntimeError> {
    let Some(enforcer) = &backend.enforcer else {
        backend
            .network_isolation_verified
            .store(false, Ordering::SeqCst);
        return Ok(false);
    };
    if backend.kind == BackendKind::Podman && !is_podman_rootful_local(backend).await? {
        backend
            .network_isolation_verified
            .store(false, Ordering::SeqCst);
        return Ok(false);
    }
    let status = enforcer.verify().await?;
    backend
        .network_isolation_verified
        .store(status.is_verified, Ordering::SeqCst);
    Ok(status.is_verified)
}

async fn is_podman_rootful_local(backend: &DockerBackend) -> Result<bool, RuntimeError> {
    let output = backend
        .output(
            &[
                "info",
                "--format",
                "{{.Host.Security.Rootless}} {{.Host.ServiceIsRemote}}",
            ],
            "inspect Podman rootless status",
        )
        .await?;
    if !output.is_success {
        return Ok(false);
    }
    let text = std::str::from_utf8(&output.stdout).unwrap_or("").trim();
    Ok(text == "false false")
}

/// Create a per-session isolated bridge network and apply host firewall rules before container start.
pub(super) async fn create_isolated_network(
    backend: &DockerBackend,
    container_name: &str,
    isolation: &NetworkIsolationSpec,
) -> Result<IsolatedNetworkState, RuntimeError> {
    isolation.ensure_valid()?;
    let enforcer = backend
        .enforcer
        .as_ref()
        .filter(|e| e.is_verified() && backend.network_isolation_verified.load(Ordering::SeqCst))
        .ok_or(RuntimeError::Unsupported(
            "verified container network isolation enforcer",
        ))?;
    let suffix = short_hex(container_name);
    let network_name = format!("gatehouse-net-{suffix}");
    let bridge_name = format!("ghbr{suffix}");
    let runtime_label = match backend.kind {
        BackendKind::Podman => "podman",
        _ => "docker",
    };
    let args = build_network_create_args(
        backend.kind,
        &network_name,
        &bridge_name,
        runtime_label,
        container_name,
        isolation.dns_servers.is_empty(),
    );
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    backend
        .run(&arg_refs, "create isolated container network")
        .await?;
    let handle = match enforcer
        .apply(
            &EnforcementTarget::ContainerBridge {
                bridge_name: bridge_name.clone(),
            },
            isolation,
        )
        .await
    {
        Ok(handle) => handle,
        Err(error) => {
            let _ = remove_network(backend, &network_name).await;
            return Err(error);
        }
    };
    Ok(IsolatedNetworkState {
        network_name,
        bridge_name,
        firewall_handle: handle.handle_id,
    })
}

pub(super) fn build_network_create_args(
    kind: BackendKind,
    network_name: &str,
    bridge_name: &str,
    runtime_label: &str,
    container_name: &str,
    is_dns_disabled: bool,
) -> Vec<String> {
    let mut args = vec![
        "network".to_owned(),
        "create".to_owned(),
        "--driver".to_owned(),
        "bridge".to_owned(),
    ];
    if kind == BackendKind::Podman {
        args.extend([
            "--interface-name".to_owned(),
            bridge_name.to_owned(),
            "--opt".to_owned(),
            "isolate=true".to_owned(),
        ]);
        if is_dns_disabled {
            // Prevent aardvark-dns from forwarding container DNS queries past the host firewall.
            args.push("--disable-dns".to_owned());
        }
    } else {
        args.extend([
            "-o".to_owned(),
            format!("com.docker.network.bridge.name={bridge_name}"),
            "-o".to_owned(),
            "com.docker.network.bridge.enable_icc=false".to_owned(),
        ]);
    }
    args.extend([
        "--label".to_owned(),
        "app.kubernetes.io/managed-by=gatehouse".to_owned(),
        "--label".to_owned(),
        format!("mochiba.dev/runtime={runtime_label}"),
        "--label".to_owned(),
        format!("mochiba.dev/session={container_name}"),
        network_name.to_owned(),
    ]);
    args
}

pub(super) async fn cleanup_isolated_network(
    backend: &DockerBackend,
    network_name: Option<&str>,
    firewall_handle: Option<&str>,
) -> Result<(), RuntimeError> {
    let mut first_error = None;
    if let (Some(handle), Some(enforcer)) = (firewall_handle, backend.enforcer.as_ref())
        && let Err(error) = enforcer.remove(handle).await
    {
        first_error.get_or_insert(error);
    }
    if let Some(network) = network_name
        && let Err(error) = remove_network(backend, network).await
    {
        first_error.get_or_insert(error);
    }
    first_error.map_or(Ok(()), Err)
}

async fn remove_network(backend: &DockerBackend, network_name: &str) -> Result<(), RuntimeError> {
    let output = backend
        .output(&["network", "rm", network_name], "remove container network")
        .await?;
    if output.is_success || is_missing_network(&output.stderr) {
        Ok(())
    } else {
        Err(RuntimeError::Backend(
            "remove container network was rejected".to_owned(),
        ))
    }
}

fn is_missing_network(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("not found") || text.contains("no such network") || text.contains("no network")
}

fn short_hex(container_name: &str) -> String {
    let hex: String = container_name
        .chars()
        .rev()
        .filter(char::is_ascii_hexdigit)
        .take(8)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if hex.is_empty() {
        "00000000".to_owned()
    } else {
        hex.to_ascii_lowercase()
    }
}

#[allow(dead_code)]
fn _assert_enforcer_object_safe(_: &dyn NetworkEnforcer) {}
