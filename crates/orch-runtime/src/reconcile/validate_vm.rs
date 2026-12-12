use std::path::{Component, Path};

use uuid::Uuid;

use super::validation::{is_valid_firewall_handle, is_valid_managed_name};
use crate::RuntimeError;

pub(super) fn ensure_libvirt_domain_identity(
    domain_name: &str,
    domain_uuid: &str,
    artifact_dir: &str,
    nwfilter_name: Option<&str>,
) -> Result<(), RuntimeError> {
    if !is_valid_managed_name(domain_name) {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "libvirt domain name has an invalid value",
        ));
    }
    if Uuid::parse_str(domain_uuid).is_err() {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "libvirt domain UUID has an invalid value",
        ));
    }
    if let Some(filter) = nwfilter_name
        && !is_valid_managed_name(filter)
    {
        return Err(RuntimeError::invalid(
            "runtime_identity.nwfilter_name",
            "libvirt nwfilter name has an invalid value",
        ));
    }
    ensure_clean_artifact_dir(artifact_dir, "runtime_identity")
}

pub(super) fn ensure_firecracker_vm_identity(
    vm_id: &str,
    pid: u32,
    api_socket: &str,
    artifact_dir: &str,
    tap_name: Option<&str>,
    firewall_handle: Option<&str>,
) -> Result<(), RuntimeError> {
    let is_valid_id = vm_id.starts_with("gatehouse-fc-")
        && vm_id.len() <= 128
        && vm_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !is_valid_id {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "Firecracker VM identifier has an invalid value",
        ));
    }
    if pid <= 1 {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "Firecracker PID must be greater than 1",
        ));
    }
    if let Some(tap) = tap_name {
        let valid_tap = !tap.is_empty()
            && tap.len() <= 15
            && tap
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
        if !valid_tap {
            return Err(RuntimeError::invalid(
                "runtime_identity.tap_name",
                "must be a valid 1-15 character Linux interface name",
            ));
        }
    }
    if let Some(handle) = firewall_handle
        && !is_valid_firewall_handle(handle)
    {
        return Err(RuntimeError::invalid(
            "runtime_identity.firewall_handle",
            "firewall handle has an invalid value",
        ));
    }
    for (field, raw) in [
        ("runtime_identity.api_socket", api_socket),
        ("runtime_identity.artifact_dir", artifact_dir),
    ] {
        let path = Path::new(raw);
        let has_traversal = path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir));
        if raw.is_empty()
            || raw.len() > 4_096
            || raw.contains('\0')
            || !path.is_absolute()
            || has_traversal
        {
            return Err(RuntimeError::invalid(
                field,
                "must be a clean absolute path",
            ));
        }
    }
    Ok(())
}

fn ensure_clean_artifact_dir(artifact_dir: &str, field: &'static str) -> Result<(), RuntimeError> {
    if artifact_dir.is_empty() || artifact_dir.len() > 4_096 || artifact_dir.contains('\0') {
        return Err(RuntimeError::invalid(
            field,
            "artifact directory has an invalid value",
        ));
    }
    let path = Path::new(artifact_dir);
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|component| !matches!(component, Component::RootDir | Component::Normal(_)))
    {
        return Err(RuntimeError::invalid(
            field,
            "artifact directory must be a clean absolute path",
        ));
    }
    Ok(())
}
