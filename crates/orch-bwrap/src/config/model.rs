use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use orch_runtime::RuntimeError;

use super::validation::{
    ensure_clean_absolute, ensure_command_path, ensure_state_dir_sun_len, ensure_valid_ro_bind_path,
};

/// Default read-only host system paths exposed into bubblewrap sandboxes.
pub const DEFAULT_RO_BIND_PATHS: &[&str] = &[
    "/usr",
    "/lib",
    "/lib64",
    "/bin",
    "/sbin",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
];

pub const MAX_RO_BIND_PATHS: usize = 64;
pub const MIN_TMPFS_SIZE_MIB: u32 = 1;
pub const MAX_TMPFS_SIZE_MIB: u32 = 4_096;
pub const MIN_MEMORY_MIB: u64 = 256;
pub const MAX_MEMORY_MIB: u64 = 1_048_576;
pub const MIN_PIDS: u32 = 64;
pub const MAX_PIDS: u32 = 65_536;
/// Conservative Unix domain socket path budget leaving headroom under Linux's 108-byte `sun_path`.
pub const SUN_LEN_BUDGET: usize = 104;
/// Maximum suffix length appended to `state_dir`: `/gatehouse-bwrap-<16hex>/i/in-7.sock` (45 bytes).
pub const SANDBOX_SOCK_SUFFIX_LEN: usize = 45;

/// Configuration for the rootless bubblewrap execution backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BwrapBackendConfig {
    pub bwrap_bin: PathBuf,
    pub pasta_bin: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub ro_bind_paths: Vec<PathBuf>,
    pub tmpfs_size_mib: u32,
    pub enable_netns_isolation: bool,
    pub enable_pasta: bool,
    pub max_memory_mib: Option<u64>,
    pub max_pids: Option<u32>,
    pub net_bridge_executable: Option<PathBuf>,
    pub shutdown_grace: Duration,
}

impl Default for BwrapBackendConfig {
    fn default() -> Self {
        Self {
            bwrap_bin: PathBuf::from("bwrap"),
            pasta_bin: None,
            state_dir: PathBuf::from("/var/lib/mochiba/bwrap"),
            ro_bind_paths: DEFAULT_RO_BIND_PATHS.iter().map(PathBuf::from).collect(),
            tmpfs_size_mib: 64,
            enable_netns_isolation: true,
            enable_pasta: false,
            max_memory_mib: None,
            max_pids: None,
            net_bridge_executable: None,
            shutdown_grace: Duration::from_secs(10),
        }
    }
}

impl BwrapBackendConfig {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        ensure_command_path(&self.bwrap_bin, "bwrap.bwrap_bin")?;
        if let Some(pasta) = &self.pasta_bin {
            ensure_command_path(pasta, "bwrap.pasta_bin")?;
        }
        ensure_clean_absolute(&self.state_dir, "bwrap.state_dir")?;
        if let Some(exe) = &self.net_bridge_executable {
            ensure_clean_absolute(exe, "bwrap.net_bridge_executable")?;
        }
        if self.ro_bind_paths.len() > MAX_RO_BIND_PATHS {
            return Err(RuntimeError::invalid(
                "bwrap.ro_bind_paths",
                "allows at most 64 read-only bind paths",
            ));
        }
        let mut seen = BTreeSet::new();
        for path in &self.ro_bind_paths {
            ensure_valid_ro_bind_path(path)?;
            if path.starts_with(&self.state_dir) || self.state_dir.starts_with(path) {
                return Err(RuntimeError::invalid(
                    "bwrap.ro_bind_paths",
                    "must not overlap bwrap.state_dir",
                ));
            }
            if !seen.insert(path) {
                return Err(RuntimeError::invalid(
                    "bwrap.ro_bind_paths",
                    "must not contain duplicate paths",
                ));
            }
        }
        if !(MIN_TMPFS_SIZE_MIB..=MAX_TMPFS_SIZE_MIB).contains(&self.tmpfs_size_mib) {
            return Err(RuntimeError::invalid(
                "bwrap.tmpfs_size_mib",
                "must be between 1 and 4096 MiB",
            ));
        }
        if let Some(mem) = self.max_memory_mib
            && !(MIN_MEMORY_MIB..=MAX_MEMORY_MIB).contains(&mem)
        {
            return Err(RuntimeError::invalid(
                "bwrap.max_memory_mib",
                "must be between 256 and 1048576 MiB",
            ));
        }
        if let Some(pids) = self.max_pids
            && !(MIN_PIDS..=MAX_PIDS).contains(&pids)
        {
            return Err(RuntimeError::invalid(
                "bwrap.max_pids",
                "must be between 64 and 65536",
            ));
        }
        if self.enable_netns_isolation && !self.enable_pasta {
            ensure_state_dir_sun_len(&self.state_dir)?;
        }
        if self.shutdown_grace.is_zero() || self.shutdown_grace > Duration::from_secs(60) {
            return Err(RuntimeError::invalid(
                "bwrap.shutdown_grace",
                "must be between 1 millisecond and 60 seconds",
            ));
        }
        Ok(())
    }

    pub fn effective_pasta_bin(&self) -> PathBuf {
        self.pasta_bin
            .clone()
            .unwrap_or_else(|| PathBuf::from("pasta"))
    }

    pub fn tmpfs_bytes(&self) -> u64 {
        u64::from(self.tmpfs_size_mib) * 1_048_576
    }
}
