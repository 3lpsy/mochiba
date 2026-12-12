use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orch_network::NetworkEnforcer;
use tokio::process::Child;

use crate::cid::CidAllocator;
use crate::jail::cleanup_artifact_dir;
use crate::portforward::FirecrackerPortForwardManager;
use crate::tap::TapManager;

const ROLLBACK_WAIT_TIMEOUT: Duration = Duration::from_millis(500);

/// Drop guard that releases CID, VMM, firewall rules, TAP, port forwarders, and artifacts on failure.
pub(super) struct SpawnGuard {
    pub(super) state_dir: PathBuf,
    pub(super) artifact_dir: PathBuf,
    pub(super) cids: Arc<CidAllocator>,
    pub(super) cid: Option<u32>,
    pub(super) tap_manager: Option<Arc<dyn TapManager>>,
    pub(super) tap_name: Option<String>,
    pub(super) network_enforcer: Option<Arc<dyn NetworkEnforcer>>,
    pub(super) firewall_handle: Option<String>,
    pub(super) port_forwarder: Option<FirecrackerPortForwardManager>,
    pub(super) child: Option<Child>,
    pub(super) armed: bool,
}

impl SpawnGuard {
    pub(super) fn disarm(&mut self) {
        self.armed = false;
        self.cid = None;
        self.tap_name = None;
        self.firewall_handle = None;
        self.port_forwarder = None;
        self.child = None;
    }

    pub(super) async fn rollback(mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        if let Some(forwarder) = self.port_forwarder.take() {
            forwarder.shutdown();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(ROLLBACK_WAIT_TIMEOUT, child.wait()).await;
        }
        if let (Some(handle), Some(enforcer)) =
            (self.firewall_handle.take(), self.network_enforcer.take())
        {
            let _ = enforcer.remove(&handle).await;
        }
        if let (Some(tap), Some(manager)) = (self.tap_name.take(), self.tap_manager.take()) {
            let _ = manager.release(&tap).await;
        }
        if let Some(cid) = self.cid.take() {
            self.cids.release(cid);
        }
        let _ = cleanup_artifact_dir(&self.state_dir, &self.artifact_dir);
    }
}

impl Drop for SpawnGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(forwarder) = self.port_forwarder.take() {
            forwarder.shutdown();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
        if let Some(cid) = self.cid.take() {
            self.cids.release(cid);
        }
        let fw = self
            .firewall_handle
            .take()
            .zip(self.network_enforcer.take());
        let tap = self.tap_name.take().zip(self.tap_manager.take());
        if (fw.is_some() || tap.is_some())
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                if let Some((rule, enforcer)) = fw {
                    let _ = enforcer.remove(&rule).await;
                }
                if let Some((tap_name, manager)) = tap {
                    let _ = manager.release(&tap_name).await;
                }
            });
        }
        let _ = cleanup_artifact_dir(&self.state_dir, &self.artifact_dir);
    }
}
