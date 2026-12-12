use std::collections::BTreeSet;
use std::path::{Component, Path};

use crate::{BackendSelection, ConfigError, OrchestratorConfig};

const MAX_RO_BIND_PATHS: usize = 64;
const MIN_TMPFS_SIZE_MIB: u32 = 1;
const MAX_TMPFS_SIZE_MIB: u32 = 4_096;
const MIN_MEMORY_MIB: u64 = 256;
const MAX_MEMORY_MIB: u64 = 1_048_576;
const MIN_PIDS: u32 = 64;
const MAX_PIDS: u32 = 65_536;
const SUN_LEN_BUDGET: usize = 104;
const SANDBOX_SOCK_SUFFIX_LEN: usize = 45;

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

pub(crate) fn ensure_bwrap(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    let bwrap = &config.bwrap;
    ensure_command_path(&bwrap.bwrap_bin, "bwrap.bwrap_bin")?;
    if let Some(pasta) = &bwrap.pasta_bin {
        ensure_command_path(pasta, "bwrap.pasta_bin")?;
    }
    ensure_clean_absolute(&bwrap.state_dir, "bwrap.state_dir")?;

    if bwrap.ro_bind_paths.len() > MAX_RO_BIND_PATHS {
        return Err(ConfigError::field(
            "bwrap.ro_bind_paths",
            "allows at most 64 read-only bind paths",
        ));
    }
    let mut seen = BTreeSet::new();
    for path in &bwrap.ro_bind_paths {
        ensure_valid_ro_bind_path(path)?;
        for protected in [
            &config.data_dir,
            &config.session_home_root,
            &bwrap.state_dir,
        ] {
            if path.starts_with(protected) || protected.starts_with(path) {
                return Err(ConfigError::field(
                    "bwrap.ro_bind_paths",
                    "must not overlap data_dir, session_home_root, or bwrap.state_dir",
                ));
            }
        }
        if !seen.insert(path) {
            return Err(ConfigError::field(
                "bwrap.ro_bind_paths",
                "must not contain duplicate paths",
            ));
        }
    }
    if !(MIN_TMPFS_SIZE_MIB..=MAX_TMPFS_SIZE_MIB).contains(&bwrap.tmpfs_size_mib) {
        return Err(ConfigError::field(
            "bwrap.tmpfs_size_mib",
            "must be between 1 and 4096 MiB",
        ));
    }
    if let Some(mem) = bwrap.max_memory_mib
        && !(MIN_MEMORY_MIB..=MAX_MEMORY_MIB).contains(&mem)
    {
        return Err(ConfigError::field(
            "bwrap.max_memory_mib",
            "must be between 256 and 1048576 MiB",
        ));
    }
    if let Some(pids) = bwrap.max_pids
        && !(MIN_PIDS..=MAX_PIDS).contains(&pids)
    {
        return Err(ConfigError::field(
            "bwrap.max_pids",
            "must be between 64 and 65536",
        ));
    }
    if config.backend == BackendSelection::Bwrap
        && bwrap.is_netns_isolation_enabled
        && !bwrap.is_pasta_enabled
    {
        let raw = bwrap
            .state_dir
            .to_str()
            .ok_or_else(|| ConfigError::field("bwrap.state_dir", "must be valid UTF-8"))?;
        let trimmed_len = raw.trim_end_matches('/').len();
        if trimmed_len + SANDBOX_SOCK_SUFFIX_LEN > SUN_LEN_BUDGET {
            return Err(ConfigError::field(
                "bwrap.state_dir",
                "path is too long for Unix domain egress sockets (SUN_LEN budget exceeded)",
            ));
        }
    }
    Ok(())
}

fn ensure_valid_ro_bind_path(path: &Path) -> Result<(), ConfigError> {
    ensure_clean_absolute(path, "bwrap.ro_bind_paths")?;
    let raw = path
        .to_str()
        .ok_or_else(|| ConfigError::field("bwrap.ro_bind_paths", "must be valid UTF-8"))?;
    if raw == "/" || raw.contains("//") {
        return Err(ConfigError::field(
            "bwrap.ro_bind_paths",
            "must not bind root or contain empty segments",
        ));
    }
    if DENIED_RO_PREFIXES
        .iter()
        .any(|denied| path == Path::new(denied) || path.starts_with(denied))
    {
        return Err(ConfigError::field(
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
        return Err(ConfigError::field(
            "bwrap.ro_bind_paths",
            "path is outside the allowlisted system roots",
        ));
    }
    Ok(())
}

fn ensure_clean_absolute(path: &Path, field: &'static str) -> Result<(), ConfigError> {
    let Some(raw) = path.to_str() else {
        return Err(ConfigError::field(field, "must be valid UTF-8"));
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
        return Err(ConfigError::field(field, "must be a clean absolute path"));
    }
    Ok(())
}

fn ensure_command_path(path: &Path, field: &'static str) -> Result<(), ConfigError> {
    let Some(raw) = path.to_str() else {
        return Err(ConfigError::field(field, "must be valid UTF-8"));
    };
    if raw.trim().is_empty() || raw.len() > 4_096 || raw.contains('\0') {
        return Err(ConfigError::field(
            field,
            "must be a non-empty command name or path",
        ));
    }
    if path.is_absolute() {
        ensure_clean_absolute(path, field)?;
    }
    Ok(())
}
