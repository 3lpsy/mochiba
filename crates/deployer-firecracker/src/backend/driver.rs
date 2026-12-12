use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use tokio::process::Command;
use uuid::Uuid;

use super::guard::ProvisionGuard;
use super::state::{collect_machine_ids, remove_staging_leftovers};
use crate::api::{FirecrackerApiClient, wait_for_socket};
use crate::config::FirecrackerConfig;
use crate::layout::{
    VmLayout, ensure_under_state_dir, exec_file_name, lease_file_path, leases_dir, path_to_str,
    read_lease, remove_dir_under_state_dir, update_lease_atomic,
};
use crate::procfs::{capture_start_time_ticks, stop_verified_vmm};
use crate::tap::TapManager;

const SOCKET_READY_TIMEOUT: Duration = Duration::from_secs(10);

impl FirecrackerConfig {
    async fn configure_and_start_vmm(
        &self,
        layout: &VmLayout,
        guest_ip: Option<Ipv4Addr>,
        tap_name: &str,
        guest_mac: &str,
    ) -> Result<(), DeployError> {
        let api = FirecrackerApiClient::new(&layout.api_socket_host);
        api.put_machine_config(self.vcpus, self.memory_mib).await?;
        let kernel_vmm = layout.vmm_kernel_path(&self.kernel_image_path)?;
        let boot_args = self.effective_boot_args(guest_ip)?;
        api.put_boot_source(&kernel_vmm, &boot_args).await?;
        api.put_drive("rootfs", &path_to_str(&layout.rootfs_vmm)?, true, false)
            .await?;
        if !self.is_oci_mode() {
            api.put_drive("seed", &path_to_str(&layout.seed_vmm)?, false, true)
                .await?;
        }
        api.put_network_interface("eth0", tap_name, guest_mac)
            .await?;
        api.start_instance().await
    }
}

#[async_trait]
impl Backend for FirecrackerConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.ensure_state_dir().await?;
        let layout = VmLayout::resolve(self, id);
        let tap_manager = TapManager::from_config(self);
        let tap_alloc = tap_manager.derive(id);
        let lease_path = lease_file_path(&self.state_dir, id);
        let mut meta = self
            .reserve_lease(id, &layout, &tap_alloc.host_dev_name)
            .await?;

        let mut guard = ProvisionGuard {
            id,
            state_dir: self.state_dir.clone(),
            artifact_dir: layout.artifact_dir.clone(),
            api_socket: layout.api_socket_host.clone(),
            lease_path: lease_path.clone(),
            tap_manager: tap_manager.clone(),
            tap_name: tap_alloc.host_dev_name.clone(),
            tap_allocated: false,
            child: None,
            pid: None,
            start_time_ticks: None,
            armed: true,
        };

        let result: Result<(), DeployError> = async {
            layout.create_dirs()?;
            self.prepare_assets(id, bootstrap, &layout).await?;
            tap_manager.allocate(id).await?;
            guard.tap_allocated = true;

            let vmm_cmd = layout.build_vmm_command(self)?;
            let child = Command::new(&vmm_cmd.program)
                .args(&vmm_cmd.args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| DeployError::Unavailable)?;
            guard.child = Some(child);

            let pid = guard
                .child
                .as_ref()
                .and_then(tokio::process::Child::id)
                .ok_or(DeployError::Unavailable)?;
            // Fail closed if /proc/<pid>/stat cannot be captured so destroy() can always verify the VMM.
            let start_ticks = capture_start_time_ticks(pid).ok_or(DeployError::Unavailable)?;
            meta.pid = Some(pid);
            meta.start_time_ticks = Some(start_ticks);
            guard.pid = Some(pid);
            guard.start_time_ticks = Some(start_ticks);
            update_lease_atomic(&lease_path, &meta)?;

            let child_ref = guard.child.as_mut().ok_or(DeployError::Unavailable)?;
            wait_for_socket(&layout.api_socket_host, child_ref, SOCKET_READY_TIMEOUT).await?;

            self.configure_and_start_vmm(
                &layout,
                meta.guest_ip,
                &tap_alloc.host_dev_name,
                &tap_alloc.guest_mac,
            )
            .await
        }
        .await;

        match result {
            Ok(()) => {
                if let Some(mut child) = guard.disarm() {
                    tokio::spawn(async move {
                        let _ = child.wait().await;
                    });
                }
                Ok(())
            }
            Err(error) => {
                guard.rollback().await;
                Err(error)
            }
        }
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        self.ensure_state_dir().await?;
        let lease_path = lease_file_path(&self.state_dir, id);
        let tap_manager = TapManager::from_config(self);

        if let Some(meta) = read_lease(&lease_path)? {
            if meta.compute_id != id {
                return Err(DeployError::Conflict);
            }
            ensure_under_state_dir(&self.state_dir, &meta.artifact_dir)?;
            if let (Some(pid), Some(start)) = (meta.pid, meta.start_time_ticks) {
                stop_verified_vmm(pid, start, Some(&meta.api_socket)).await?;
            }
            tap_manager.release(&meta.tap_name).await?;
            remove_dir_under_state_dir(&self.state_dir, &meta.artifact_dir)?;
        } else {
            let derived = tap_manager.derive(id);
            let _ = tap_manager.release(&derived.host_dev_name).await;
        }

        let default_layout = VmLayout::resolve(self, id);
        remove_dir_under_state_dir(&self.state_dir, &default_layout.artifact_dir)?;
        remove_staging_leftovers(&self.state_dir, id);

        match fs::remove_file(&lease_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(_) => Err(DeployError::Unavailable),
        }
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        self.ensure_state_dir().await?;
        let state_dir = self.state_dir.clone();
        let exec_name = exec_file_name(&self.firecracker_bin).to_owned();
        tokio::task::spawn_blocking(move || {
            let mut ids = BTreeSet::new();
            collect_machine_ids(&leases_dir(&state_dir), true, &mut ids)?;
            collect_machine_ids(&state_dir, false, &mut ids)?;
            let jailed_root = state_dir.join("j").join(exec_name);
            if jailed_root.is_dir() {
                collect_machine_ids(&jailed_root, false, &mut ids)?;
            }
            Ok(ids.into_iter().collect())
        })
        .await
        .map_err(|_| DeployError::Unavailable)?
    }
}
