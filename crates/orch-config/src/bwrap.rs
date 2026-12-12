use std::path::PathBuf;

/// Default allowlisted read-only host system paths exposed into bubblewrap sandboxes.
pub const DEFAULT_BWRAP_RO_BIND_PATHS: &[&str] = &[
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

/// Configuration for the rootless Linux bubblewrap (`bwrap`) execution backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BwrapRuntimeConfig {
    pub bwrap_bin: PathBuf,
    pub pasta_bin: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub ro_bind_paths: Vec<PathBuf>,
    pub tmpfs_size_mib: u32,
    pub is_netns_isolation_enabled: bool,
    pub is_pasta_enabled: bool,
    pub max_memory_mib: Option<u64>,
    pub max_pids: Option<u32>,
}

impl BwrapRuntimeConfig {
    pub fn default_with_data_dir(data_dir: &std::path::Path) -> Self {
        Self {
            bwrap_bin: PathBuf::from("bwrap"),
            pasta_bin: None,
            state_dir: data_dir.join("bwrap"),
            ro_bind_paths: DEFAULT_BWRAP_RO_BIND_PATHS
                .iter()
                .map(PathBuf::from)
                .collect(),
            tmpfs_size_mib: 64,
            is_netns_isolation_enabled: true,
            is_pasta_enabled: false,
            max_memory_mib: None,
            max_pids: None,
        }
    }
}
