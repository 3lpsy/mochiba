use std::path::{Component, Path};

use orch_runtime::RuntimeError;

use super::model::{SANDBOX_SOCK_SUFFIX_LEN, SUN_LEN_BUDGET};

const ALLOWED_RO_PREFIXES: &[&str] = &[
    "/usr",
    "/lib",
    "/lib64",
    "/lib32",
    "/bin",
    "/sbin",
    "/opt",
    "/etc/ssl",
    "/etc/pki",
    "/etc/ca-certificates",
    "/etc/alternatives",
    "/etc/ld.so.conf.d",
    "/nix/store",
];

const ALLOWED_RO_EXACT: &[&str] = &[
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
];

const DENIED_RO_PREFIXES: &[&str] = &[
    "/proc",
    "/sys",
    "/dev",
    "/etc/shadow",
    "/root",
    "/home",
    "/run",
    "/var/run",
    "/tmp",
];

/// Validate a clean absolute path without traversal components or NUL bytes.
pub fn ensure_clean_absolute(path: &Path, field: &'static str) -> Result<(), RuntimeError> {
    let Some(raw) = path.to_str() else {
        return Err(RuntimeError::invalid(field, "must be valid UTF-8"));
    };
    if raw.is_empty()
        || raw.len() > 4_096
        || raw.contains('\0')
        || !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return Err(RuntimeError::invalid(
            field,
            "must be a clean absolute path",
        ));
    }
    Ok(())
}

/// Validate that a read-only host bind path is strictly within the system allowlist.
pub fn ensure_valid_ro_bind_path(path: &Path) -> Result<(), RuntimeError> {
    ensure_clean_absolute(path, "bwrap.ro_bind_paths")?;
    let raw = path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("bwrap.ro_bind_paths", "must be valid UTF-8"))?;
    if raw == "/" || raw.contains("//") {
        return Err(RuntimeError::invalid(
            "bwrap.ro_bind_paths",
            "must not bind root or contain empty path segments",
        ));
    }
    if DENIED_RO_PREFIXES
        .iter()
        .any(|denied| path == Path::new(denied) || path.starts_with(denied))
    {
        return Err(RuntimeError::invalid(
            "bwrap.ro_bind_paths",
            "sensitive host path is denied",
        ));
    }
    let is_allowed = ALLOWED_RO_EXACT
        .iter()
        .any(|exact| path == Path::new(exact))
        || ALLOWED_RO_PREFIXES
            .iter()
            .any(|prefix| path == Path::new(prefix) || path.starts_with(prefix));
    if !is_allowed {
        return Err(RuntimeError::invalid(
            "bwrap.ro_bind_paths",
            "path is outside the allowlisted system roots",
        ));
    }
    Ok(())
}

/// Verify that `state_dir` leaves enough room for compact Unix domain socket paths under `SUN_LEN`.
pub fn ensure_state_dir_sun_len(state_dir: &Path) -> Result<(), RuntimeError> {
    let raw = state_dir
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("bwrap.state_dir", "must be valid UTF-8"))?;
    let trimmed_len = raw.trim_end_matches('/').len();
    if trimmed_len + SANDBOX_SOCK_SUFFIX_LEN > SUN_LEN_BUDGET {
        return Err(RuntimeError::invalid(
            "bwrap.state_dir",
            "path is too long for Unix domain egress sockets (SUN_LEN budget exceeded)",
        ));
    }
    Ok(())
}

pub(super) fn ensure_command_path(path: &Path, field: &'static str) -> Result<(), RuntimeError> {
    let Some(raw) = path.to_str() else {
        return Err(RuntimeError::invalid(field, "must be valid UTF-8"));
    };
    if raw.trim().is_empty() || raw.len() > 4_096 || raw.contains('\0') {
        return Err(RuntimeError::invalid(
            field,
            "must be a non-empty command name or path",
        ));
    }
    if path.is_absolute() {
        ensure_clean_absolute(path, field)?;
    }
    Ok(())
}
