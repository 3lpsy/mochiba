use super::identity::PersistedRuntimeIdentity;
use super::validate_bwrap::ensure_bwrap_identity;
use super::validate_vm::{ensure_firecracker_vm_identity, ensure_libvirt_domain_identity};
use crate::{RuntimeError, RuntimeProcessId};

pub(super) fn ensure_persisted_identity(
    identity: &PersistedRuntimeIdentity,
) -> Result<(), RuntimeError> {
    match identity {
        PersistedRuntimeIdentity::Local { pid, pgid, .. } => {
            if *pid <= 1 || *pgid <= 1 {
                return Err(RuntimeError::invalid(
                    "runtime_identity",
                    "local process identifiers must be greater than 1",
                ));
            }
            Ok(())
        }
        PersistedRuntimeIdentity::Container {
            container_name,
            network_name,
            firewall_handle,
        } => ensure_container_identity(
            container_name,
            network_name.as_deref(),
            firewall_handle.as_deref(),
        ),
        PersistedRuntimeIdentity::KubernetesPod {
            namespace,
            pod_name,
            pod_uid,
            secret_name,
            network_policy_name,
            workspace_secret_name,
        } => ensure_kubernetes_pod_identity(
            namespace,
            pod_name,
            pod_uid,
            secret_name.as_deref(),
            network_policy_name.as_deref(),
            workspace_secret_name.as_deref(),
        ),
        PersistedRuntimeIdentity::LibvirtDomain {
            domain_name,
            domain_uuid,
            artifact_dir,
            nwfilter_name,
        } => ensure_libvirt_domain_identity(
            domain_name,
            domain_uuid,
            artifact_dir,
            nwfilter_name.as_deref(),
        ),
        PersistedRuntimeIdentity::FirecrackerVm {
            vm_id,
            pid,
            api_socket,
            artifact_dir,
            tap_name,
            firewall_handle,
            ..
        } => ensure_firecracker_vm_identity(
            vm_id,
            *pid,
            api_socket,
            artifact_dir,
            tap_name.as_deref(),
            firewall_handle.as_deref(),
        ),
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id,
            pid,
            pgid,
            pasta_pid,
            pasta_start_time_ticks,
            state_dir,
            ..
        } => ensure_bwrap_identity(
            sandbox_id,
            *pid,
            *pgid,
            *pasta_pid,
            *pasta_start_time_ticks,
            state_dir,
        ),
        PersistedRuntimeIdentity::Opaque { process_id } => {
            RuntimeProcessId::parse(process_id.clone())?;
            Ok(())
        }
    }
}

fn ensure_container_identity(
    container_name: &str,
    network_name: Option<&str>,
    firewall_handle: Option<&str>,
) -> Result<(), RuntimeError> {
    if !is_valid_managed_name(container_name) {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "container name has an invalid value",
        ));
    }
    if let Some(network) = network_name
        && !is_valid_managed_name(network)
    {
        return Err(RuntimeError::invalid(
            "runtime_identity.network_name",
            "container network name has an invalid value",
        ));
    }
    if let Some(handle) = firewall_handle
        && !is_valid_firewall_handle(handle)
    {
        return Err(RuntimeError::invalid(
            "runtime_identity.firewall_handle",
            "firewall handle has an invalid value",
        ));
    }
    Ok(())
}

fn ensure_kubernetes_pod_identity(
    namespace: &str,
    pod_name: &str,
    pod_uid: &str,
    secret_name: Option<&str>,
    network_policy_name: Option<&str>,
    workspace_secret_name: Option<&str>,
) -> Result<(), RuntimeError> {
    if !is_k8s_dns_label(namespace) {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "Kubernetes namespace has an invalid value",
        ));
    }
    if !pod_name.starts_with("gatehouse-") || !is_k8s_dns_label(pod_name) {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "Kubernetes pod name has an invalid value",
        ));
    }
    if pod_uid.is_empty()
        || pod_uid.len() > 128
        || !pod_uid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "Kubernetes pod UID has an invalid value",
        ));
    }
    for (field, value) in [
        ("runtime_identity.secret_name", secret_name),
        ("runtime_identity.network_policy_name", network_policy_name),
        (
            "runtime_identity.workspace_secret_name",
            workspace_secret_name,
        ),
    ] {
        if let Some(name) = value
            && (!name.starts_with("gatehouse-") || !is_k8s_dns_label(name))
        {
            return Err(RuntimeError::invalid(
                field,
                "Kubernetes managed resource name has an invalid value",
            ));
        }
    }
    Ok(())
}

fn is_k8s_dns_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

pub(super) fn is_valid_managed_name(name: &str) -> bool {
    name.starts_with("gatehouse-")
        && name.len() <= 256
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub(super) fn is_valid_firewall_handle(handle: &str) -> bool {
    let has_prefix = handle.starts_with("nft:")
        || handle.starts_with("ipt:")
        || handle.starts_with("gh")
        || handle.starts_with("gatehouse-");
    has_prefix
        && handle.len() <= 64
        && handle
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":_-".contains(&byte))
}
