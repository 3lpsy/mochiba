use orch_bwrap::{BwrapBackend, BwrapBackendConfig};
use orch_config::OrchestratorConfig;

use crate::OrchestratorError;

/// Construct a `BwrapBackend` from resolved orchestrator configuration.
pub(crate) fn build_bwrap_backend(
    config: &OrchestratorConfig,
) -> Result<BwrapBackend, OrchestratorError> {
    let bwrap = &config.bwrap;
    let net_bridge_executable = std::env::current_exe().ok();
    let backend_config = BwrapBackendConfig {
        bwrap_bin: bwrap.bwrap_bin.clone(),
        pasta_bin: bwrap.pasta_bin.clone(),
        state_dir: bwrap.state_dir.clone(),
        ro_bind_paths: bwrap.ro_bind_paths.clone(),
        tmpfs_size_mib: bwrap.tmpfs_size_mib,
        enable_netns_isolation: bwrap.is_netns_isolation_enabled,
        enable_pasta: bwrap.is_pasta_enabled,
        max_memory_mib: bwrap.max_memory_mib,
        max_pids: bwrap.max_pids,
        net_bridge_executable,
        shutdown_grace: config.shutdown_grace,
    };
    Ok(BwrapBackend::new(backend_config)?)
}
