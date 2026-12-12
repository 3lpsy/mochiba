use std::collections::BTreeSet;
use std::path::{Component, Path};

use super::types::{
    LaunchSpec, MAX_PUBLISHED_PORTS, Mount, PublishedPort, ResourceLimits, RuntimeIdentity,
};
pub(super) use super::validate_extras::{
    ensure_network_isolation, ensure_pem_bundle, ensure_staged_workspace,
};
use crate::RuntimeError;

pub(super) fn ensure_launch_spec(spec: &LaunchSpec) -> Result<(), RuntimeError> {
    if spec.auth_files.len() > 1 {
        return Err(RuntimeError::invalid(
            "auth_files",
            "at most one native account is allowed",
        ));
    }
    for file in &spec.auth_files {
        file.ensure_valid()?;
    }
    if let Some(ca_pem) = &spec.mcp_ca_pem {
        ensure_pem_bundle(ca_pem, "mcp_ca_pem")?;
    }
    if let Some(ca_pem) = &spec.proxy_ca_pem {
        ensure_pem_bundle(ca_pem, "proxy_ca_pem")?;
    }
    if let Some(isolation) = &spec.network_isolation {
        ensure_network_isolation(isolation)?;
    }
    if let Some(staged) = &spec.staged_workspace {
        ensure_staged_workspace(staged)?;
    }
    ensure_text(&spec.executable, "executable", 4_096)?;
    if spec.arguments.len() > 1_024 {
        return Err(RuntimeError::invalid("arguments", "too many arguments"));
    }
    for argument in &spec.arguments {
        ensure_text_allow_empty(argument, "arguments", 65_536)?;
    }
    if spec.environment.len() > 512 {
        return Err(RuntimeError::invalid(
            "environment",
            "too many environment variables",
        ));
    }
    ensure_absolute(&spec.working_directory, "working_directory")?;
    ensure_absolute(&spec.home_directory, "home_directory")?;
    ensure_identity(&spec.identity)?;
    ensure_mounts(&spec.mounts)?;
    ensure_ports(&spec.published_ports)?;
    ensure_limits(&spec.resource_limits)?;
    if let Some(image) = &spec.container_image {
        ensure_pinned_image(image)?;
    }
    Ok(())
}

pub(super) fn ensure_text(
    value: &str,
    field: &'static str,
    max: usize,
) -> Result<(), RuntimeError> {
    if value.trim().is_empty() {
        return Err(RuntimeError::invalid(field, "must not be empty"));
    }
    ensure_text_allow_empty(value, field, max)
}

fn ensure_text_allow_empty(
    value: &str,
    field: &'static str,
    max: usize,
) -> Result<(), RuntimeError> {
    if value.len() > max || value.contains('\0') {
        return Err(RuntimeError::invalid(field, "has an invalid encoded value"));
    }
    Ok(())
}

pub(crate) fn ensure_absolute(path: &Path, field: &'static str) -> Result<(), RuntimeError> {
    if !path.is_absolute() {
        return Err(RuntimeError::invalid(field, "must be absolute"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(RuntimeError::invalid(
            field,
            "must not contain traversal components",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_identity(identity: &RuntimeIdentity) -> Result<(), RuntimeError> {
    if let RuntimeIdentity::Unix {
        supplementary_groups,
        ..
    } = identity
    {
        if supplementary_groups.len() > 64 {
            return Err(RuntimeError::invalid(
                "identity.supplementary_groups",
                "too many groups",
            ));
        }
        if supplementary_groups.iter().collect::<BTreeSet<_>>().len() != supplementary_groups.len()
        {
            return Err(RuntimeError::invalid(
                "identity.supplementary_groups",
                "contains duplicate groups",
            ));
        }
    }
    Ok(())
}

fn ensure_mounts(mounts: &[Mount]) -> Result<(), RuntimeError> {
    if mounts.len() > 128 {
        return Err(RuntimeError::invalid("mounts", "too many mounts"));
    }
    let mut targets = BTreeSet::new();
    for mount in mounts {
        ensure_absolute(&mount.source, "mounts.source")?;
        ensure_absolute(&mount.target, "mounts.target")?;
        if !targets.insert(&mount.target) {
            return Err(RuntimeError::invalid("mounts.target", "duplicate target"));
        }
    }
    Ok(())
}

fn ensure_ports(ports: &[PublishedPort]) -> Result<(), RuntimeError> {
    if ports.len() > MAX_PUBLISHED_PORTS {
        return Err(RuntimeError::invalid(
            "published_ports",
            "at most 8 published ports are allowed",
        ));
    }
    let mut names = BTreeSet::new();
    let mut numbers = BTreeSet::new();
    for port in ports {
        ensure_text(&port.name, "published_ports.name", 64)?;
        if port.container_port == 0 {
            return Err(RuntimeError::invalid(
                "published_ports.container_port",
                "must be greater than zero",
            ));
        }
        if !names.insert(&port.name) || !numbers.insert(port.container_port) {
            return Err(RuntimeError::invalid("published_ports", "duplicate port"));
        }
    }
    Ok(())
}

fn ensure_limits(limits: &ResourceLimits) -> Result<(), RuntimeError> {
    if limits.memory_bytes == Some(0) || limits.pids == Some(0) {
        return Err(RuntimeError::invalid(
            "resource_limits",
            "limits must be greater than zero",
        ));
    }
    if limits
        .cpu_cores
        .is_some_and(|cores| !cores.is_finite() || cores <= 0.0 || cores > 1_024.0)
    {
        return Err(RuntimeError::invalid(
            "resource_limits.cpu_cores",
            "must be finite and between 0 and 1024",
        ));
    }
    Ok(())
}

fn ensure_pinned_image(image: &str) -> Result<(), RuntimeError> {
    if orch_image_ref::ensure_digest_pinned(image).is_err() {
        return Err(RuntimeError::invalid(
            "container_image",
            "must be pinned with an sha256 digest",
        ));
    }
    Ok(())
}
