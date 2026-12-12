use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use gatehouse_wire::RuntimeCapability;
use orch_runtime::{BackendKind, LaunchSpec, NetworkIsolationSpec, NetworkPolicy, RuntimeError};

use super::trust::TrustFile;

/// Extra isolation metadata forwarded to backends that enforce `RuntimeCapability::NetworkIsolation`.
#[derive(Debug, Clone, Default)]
pub struct PolicyIsolationOptions {
    pub session_key: Option<String>,
    pub dns_servers: Vec<IpAddr>,
    pub is_cluster_dns_allowed: bool,
    pub extra_allowed_tcp: Vec<SocketAddr>,
}

pub(super) fn ensure_egress_bind_compatible(
    kind: BackendKind,
    bind: IpAddr,
    is_tier2: bool,
) -> Result<(), RuntimeError> {
    if kind == BackendKind::Firemage && is_tier2 {
        if bind.is_unspecified() || bind.is_multicast() {
            return Err(RuntimeError::invalid(
                "proxy_bind",
                "proxy bind address must be a specific unicast IP",
            ));
        }
        return Ok(());
    }
    ensure_backend_bind_compatible(kind, bind)
}

pub(super) fn ensure_backend_bind_compatible(
    kind: BackendKind,
    bind: IpAddr,
) -> Result<(), RuntimeError> {
    if bind.is_unspecified() || bind.is_multicast() {
        return Err(RuntimeError::invalid(
            "proxy_bind",
            "proxy bind address must be a specific unicast IP",
        ));
    }
    match kind {
        BackendKind::Local => Ok(()),
        BackendKind::Bwrap if bind.is_loopback() => Ok(()),
        BackendKind::Bwrap => Err(RuntimeError::invalid(
            "proxy_bind",
            "bubblewrap policy proxy requires a loopback bind address",
        )),
        BackendKind::Docker
        | BackendKind::Podman
        | BackendKind::Kubernetes
        | BackendKind::Libvirt
        | BackendKind::Firecracker
            if !bind.is_loopback() =>
        {
            Ok(())
        }
        BackendKind::Docker
        | BackendKind::Podman
        | BackendKind::Kubernetes
        | BackendKind::Libvirt
        | BackendKind::Firecracker => Err(RuntimeError::invalid(
            "proxy_bind",
            "non-local policy proxy requires a non-loopback bind address",
        )),
        BackendKind::Firemage => Err(RuntimeError::Unsupported(
            "policy proxy on this runtime backend",
        )),
    }
}

pub(super) fn ensure_home_binding(
    kind: BackendKind,
    host_home: &Path,
    spec: &LaunchSpec,
) -> Result<(), RuntimeError> {
    match kind {
        BackendKind::Local => {
            if spec.home_directory != host_home
                || spec.container_image.is_some()
                || !spec.mounts.is_empty()
            {
                return Err(RuntimeError::invalid(
                    "proxy_home",
                    "local policy proxy is bound to the session home",
                ));
            }
            Ok(())
        }
        BackendKind::Docker | BackendKind::Podman | BackendKind::Bwrap => {
            let has_home_mount = spec.mounts.iter().any(|mount| {
                mount.target == spec.home_directory
                    && std::fs::canonicalize(&mount.source).is_ok_and(|source| source == host_home)
            });
            if !has_home_mount {
                return Err(RuntimeError::invalid(
                    "proxy_home",
                    "container policy proxy requires session home bind mount",
                ));
            }
            Ok(())
        }
        BackendKind::Kubernetes
        | BackendKind::Libvirt
        | BackendKind::Firecracker
        | BackendKind::Firemage => Ok(()),
    }
}

pub(super) fn derive_session_key(explicit: Option<&str>, fallback_username: &str) -> String {
    let source = explicit.unwrap_or(fallback_username);
    let mut sanitized: String = source
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .map(|b| (b as char).to_ascii_lowercase())
        .take(48)
        .collect();
    while sanitized.starts_with('-') {
        sanitized.remove(0);
    }
    while sanitized.ends_with('-') {
        sanitized.pop();
    }
    if sanitized.is_empty() {
        "gh-session".to_owned()
    } else if !sanitized.starts_with("gh-") {
        let mut prefixed = format!("gh-{sanitized}");
        prefixed.truncate(64);
        while prefixed.ends_with('-') {
            prefixed.pop();
        }
        prefixed
    } else {
        sanitized
    }
}

pub(super) fn apply_isolation_handoff(
    inner_spec: &mut LaunchSpec,
    inner_caps: &BTreeSet<RuntimeCapability>,
    proxy_address: SocketAddr,
    session_key: &str,
    options: &PolicyIsolationOptions,
) -> Result<(), RuntimeError> {
    if inner_spec.network != NetworkPolicy::Policy {
        return Ok(());
    }
    if inner_caps.contains(&RuntimeCapability::NetworkIsolation) {
        let isolation = NetworkIsolationSpec {
            session_key: session_key.to_owned(),
            proxy_address,
            dns_servers: options.dns_servers.clone(),
            is_cluster_dns_allowed: options.is_cluster_dns_allowed,
            extra_allowed_tcp: options.extra_allowed_tcp.clone(),
        };
        isolation.ensure_valid()?;
        inner_spec.network_isolation = Some(isolation);
    } else {
        inner_spec.network = NetworkPolicy::Outbound;
        inner_spec.network_isolation = None;
    }
    Ok(())
}

pub(super) fn resolve_runtime_trust_path(
    kind: BackendKind,
    spec: &LaunchSpec,
    trust: &TrustFile,
    inner_spec: &mut LaunchSpec,
) -> PathBuf {
    match kind {
        BackendKind::Kubernetes => {
            inner_spec.proxy_ca_pem = Some(trust.trust_pem().to_owned());
            PathBuf::from("/var/run/mochiba/proxy-ca.pem")
        }
        BackendKind::Libvirt | BackendKind::Firecracker => {
            inner_spec.proxy_ca_pem = Some(trust.trust_pem().to_owned());
            spec.home_directory.join(&trust.file_name)
        }
        _ => spec.home_directory.join(&trust.file_name),
    }
}
