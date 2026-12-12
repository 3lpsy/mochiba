use std::net::{IpAddr, SocketAddr};

use super::types::{NetworkIsolationSpec, StagedWorkspaceInput};
use super::validation::{ensure_absolute, ensure_text};
use crate::RuntimeError;

pub(crate) fn ensure_pem_bundle(pem: &str, field: &'static str) -> Result<(), RuntimeError> {
    if pem.is_empty()
        || pem.len() > 65_536
        || pem.contains('\0')
        || !pem.contains("BEGIN CERTIFICATE")
    {
        return Err(RuntimeError::invalid(
            field,
            "must be a valid PEM certificate bundle",
        ));
    }
    Ok(())
}

pub(super) fn ensure_network_isolation(spec: &NetworkIsolationSpec) -> Result<(), RuntimeError> {
    let bytes = spec.session_key.as_bytes();
    let valid_key = !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-');
    if !valid_key {
        return Err(RuntimeError::invalid(
            "network_isolation.session_key",
            "must be 1-64 lowercase ASCII alphanumeric or hyphen characters",
        ));
    }
    ensure_unicast_endpoint(spec.proxy_address, "network_isolation.proxy_address")?;
    if spec.dns_servers.len() > 4 {
        return Err(RuntimeError::invalid(
            "network_isolation.dns_servers",
            "at most 4 DNS servers are allowed",
        ));
    }
    for ip in &spec.dns_servers {
        ensure_unicast_ip(*ip, "network_isolation.dns_servers")?;
    }
    if spec.extra_allowed_tcp.len() > 4 {
        return Err(RuntimeError::invalid(
            "network_isolation.extra_allowed_tcp",
            "at most 4 extra TCP endpoints are allowed",
        ));
    }
    for addr in &spec.extra_allowed_tcp {
        ensure_unicast_endpoint(*addr, "network_isolation.extra_allowed_tcp")?;
    }
    Ok(())
}

pub(super) fn ensure_staged_workspace(staged: &StagedWorkspaceInput) -> Result<(), RuntimeError> {
    match staged {
        StagedWorkspaceInput::Directory { host_path } => {
            ensure_absolute(host_path, "staged_workspace.host_path")
        }
        StagedWorkspaceInput::Bundle {
            path,
            sha256,
            commit,
            canonical_url,
        } => {
            ensure_absolute(path, "staged_workspace.path")?;
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(RuntimeError::invalid(
                    "staged_workspace.sha256",
                    "must be a 64-character hex digest",
                ));
            }
            if !(40..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(RuntimeError::invalid(
                    "staged_workspace.commit",
                    "must be a 40-64 character hex commit hash",
                ));
            }
            ensure_canonical_git_url(canonical_url)
        }
    }
}

fn ensure_canonical_git_url(canonical_url: &str) -> Result<(), RuntimeError> {
    ensure_text(canonical_url, "staged_workspace.canonical_url", 2_048)?;
    let trimmed = canonical_url.trim();
    let has_safe_scheme = trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("ssh://")
        || trimmed.starts_with("git://")
        || trimmed.starts_with("git@");
    if trimmed.starts_with('-') || !has_safe_scheme {
        return Err(RuntimeError::invalid(
            "staged_workspace.canonical_url",
            "must be a valid remote Git URL without leading option dashes",
        ));
    }
    Ok(())
}

fn ensure_unicast_ip(ip: IpAddr, field: &'static str) -> Result<(), RuntimeError> {
    if ip.is_unspecified() || ip.is_multicast() {
        return Err(RuntimeError::invalid(
            field,
            "must be a specific unicast IP address",
        ));
    }
    Ok(())
}

fn ensure_unicast_endpoint(addr: SocketAddr, field: &'static str) -> Result<(), RuntimeError> {
    ensure_unicast_ip(addr.ip(), field)?;
    if addr.port() == 0 {
        return Err(RuntimeError::invalid(
            field,
            "port must be greater than zero",
        ));
    }
    Ok(())
}
