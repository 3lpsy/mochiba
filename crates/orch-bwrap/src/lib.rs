//! Rootless Linux bubblewrap (`bwrap`) + `pasta`/netns execution backend.

mod args;
mod backend;
mod config;
mod network;
mod platform;
mod process;
mod reconcile;
mod runner;
mod seccomp;

#[cfg(test)]
mod tests;

pub use backend::BwrapBackend;
pub use config::{
    BwrapBackendConfig, DEFAULT_RO_BIND_PATHS, MAX_MEMORY_MIB, MAX_PIDS, MAX_RO_BIND_PATHS,
    MAX_TMPFS_SIZE_MIB, MIN_MEMORY_MIB, MIN_PIDS, MIN_TMPFS_SIZE_MIB, SUN_LEN_BUDGET,
    ensure_clean_absolute, ensure_state_dir_sun_len, ensure_valid_ro_bind_path,
};
pub use network::{NetBridgeConfig, run_bwrap_net_bridge};
