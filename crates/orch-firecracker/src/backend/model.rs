use std::collections::BTreeMap;
use std::sync::Arc;

use orch_network::NetworkEnforcer;
use orch_runtime::{RuntimeError, RuntimeProcessId};
use tokio::sync::Mutex;

use super::vmm::{SystemVmmLauncher, VmmLauncher};
use crate::cid::CidAllocator;
use crate::config::{BootSourceConfig, FirecrackerBackendConfig};
use crate::process::FirecrackerProcess;
use crate::rootfs::{
    OciImageUnpacker, SystemOciImageUnpacker, SystemWorkspaceDriveBuilder, WorkspaceDriveBuilder,
};
use crate::tap::{SystemTapManager, TapManager};

/// Firecracker microVM `ExecutionBackend`.
pub struct FirecrackerBackend {
    pub(super) config: FirecrackerBackendConfig,
    pub(super) cids: Arc<CidAllocator>,
    pub(super) unpacker: Arc<dyn OciImageUnpacker>,
    pub(super) workspace_builder: Arc<dyn WorkspaceDriveBuilder>,
    pub(super) tap_manager: Option<Arc<dyn TapManager>>,
    pub(super) network_enforcer: Option<Arc<dyn NetworkEnforcer>>,
    pub(super) launcher: Arc<dyn VmmLauncher>,
    // Strong Arc keeps ownership of VMM/CID/TAP cleanup even if callers drop RunningProcess.
    pub(super) processes: Mutex<BTreeMap<RuntimeProcessId, Arc<FirecrackerProcess>>>,
}

impl FirecrackerBackend {
    pub fn new(config: FirecrackerBackendConfig) -> Result<Self, RuntimeError> {
        config.ensure_valid()?;
        let cids = Arc::new(CidAllocator::new(
            config.vsock.cid_min,
            config.vsock.cid_max,
        )?);
        let staging_root = config.state_dir.join("staging");
        let unpacker: Arc<dyn OciImageUnpacker> = match &config.boot_source {
            BootSourceConfig::OciImage {
                image_puller_bin,
                mkfs_ext4_bin,
                ..
            } => Arc::new(
                SystemOciImageUnpacker::new(image_puller_bin.clone(), mkfs_ext4_bin.clone())
                    .with_staging_root(staging_root),
            ),
            BootSourceConfig::ByoDrive { .. } => Arc::new(
                SystemOciImageUnpacker::new("podman", "mkfs.ext4").with_staging_root(staging_root),
            ),
        };
        let workspace_builder: Arc<dyn WorkspaceDriveBuilder> = Arc::new(
            SystemWorkspaceDriveBuilder::new(config.mkfs_ext4_bin.clone()),
        );
        let tap_manager: Option<Arc<dyn TapManager>> = config.network.as_ref().map(|net| {
            let mut manager =
                SystemTapManager::new(net.tap_prefix.clone(), net.ip_helper_bin.clone());
            if let Some(jailer) = &config.jailer {
                manager = manager.with_owner(jailer.uid, jailer.gid);
            }
            Arc::new(manager) as Arc<dyn TapManager>
        });
        Ok(Self {
            config,
            cids,
            unpacker,
            workspace_builder,
            tap_manager,
            network_enforcer: None,
            launcher: Arc::new(SystemVmmLauncher),
            processes: Mutex::new(BTreeMap::new()),
        })
    }

    #[must_use]
    pub fn with_oci_unpacker(mut self, unpacker: Arc<dyn OciImageUnpacker>) -> Self {
        self.unpacker = unpacker;
        self
    }

    #[must_use]
    pub fn with_workspace_builder(mut self, builder: Arc<dyn WorkspaceDriveBuilder>) -> Self {
        self.workspace_builder = builder;
        self
    }

    #[must_use]
    pub fn with_tap_manager(mut self, tap_manager: Arc<dyn TapManager>) -> Self {
        self.tap_manager = Some(tap_manager);
        self
    }

    #[must_use]
    pub fn with_network_enforcer(mut self, enforcer: Arc<dyn NetworkEnforcer>) -> Self {
        self.network_enforcer = Some(enforcer);
        self
    }

    /// Run startup verification for host TAP packet isolation.
    pub async fn verify_network_isolation(&self) -> Result<(), RuntimeError> {
        if !self.config.is_network_isolation_enabled || self.config.network.is_none() {
            return Ok(());
        }
        let Some(enforcer) = &self.network_enforcer else {
            return Err(RuntimeError::Unsupported(
                "Firecracker network isolation enforcer not configured",
            ));
        };
        let status = enforcer.verify().await?;
        if !status.is_verified {
            return Err(RuntimeError::Backend(format!(
                "Firecracker network enforcer verification failed: {}",
                status.detail
            )));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn with_vmm_launcher(mut self, launcher: Arc<dyn VmmLauncher>) -> Self {
        self.launcher = launcher;
        self
    }

    pub fn config(&self) -> &FirecrackerBackendConfig {
        &self.config
    }

    pub fn active_cid_count(&self) -> usize {
        self.cids.active_count()
    }
}
