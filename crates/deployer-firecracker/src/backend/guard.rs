use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Child;
use uuid::Uuid;

use super::state::remove_staging_leftovers;
use crate::layout::remove_dir_under_state_dir;
use crate::procfs::stop_verified_vmm;
use crate::tap::TapManager;

const ROLLBACK_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Rollback guard ensuring VMM child, TAP, artifact dir, staging dirs, and lease file are cleaned on failure or drop.
pub(super) struct ProvisionGuard {
    pub(super) id: Uuid,
    pub(super) state_dir: PathBuf,
    pub(super) artifact_dir: PathBuf,
    pub(super) api_socket: PathBuf,
    pub(super) lease_path: PathBuf,
    pub(super) tap_manager: TapManager,
    pub(super) tap_name: String,
    pub(super) tap_allocated: bool,
    pub(super) child: Option<Child>,
    pub(super) pid: Option<u32>,
    pub(super) start_time_ticks: Option<u64>,
    pub(super) armed: bool,
}

impl ProvisionGuard {
    pub(super) fn disarm(&mut self) -> Option<Child> {
        self.armed = false;
        self.tap_allocated = false;
        self.pid = None;
        self.start_time_ticks = None;
        self.child.take()
    }

    pub(super) async fn rollback(mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        if let (Some(pid), Some(start)) = (self.pid.take(), self.start_time_ticks.take()) {
            let _ = stop_verified_vmm(pid, start, Some(&self.api_socket)).await;
            if let Some(mut child) = self.child.take() {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(ROLLBACK_WAIT_TIMEOUT, child.wait()).await;
            }
        } else if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(ROLLBACK_WAIT_TIMEOUT, child.wait()).await;
        }
        if self.tap_allocated {
            self.tap_allocated = false;
            let _ = self.tap_manager.release(&self.tap_name).await;
        }
        let _ = remove_dir_under_state_dir(&self.state_dir, &self.artifact_dir);
        remove_staging_leftovers(&self.state_dir, self.id);
        let _ = fs::remove_file(&self.lease_path);
    }
}

impl Drop for ProvisionGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
        if self.tap_allocated
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let manager = self.tap_manager.clone();
            let tap = self.tap_name.clone();
            handle.spawn(async move {
                let _ = manager.release(&tap).await;
            });
        }
        let _ = remove_dir_under_state_dir(&self.state_dir, &self.artifact_dir);
        remove_staging_leftovers(&self.state_dir, self.id);
        let _ = fs::remove_file(&self.lease_path);
    }
}
