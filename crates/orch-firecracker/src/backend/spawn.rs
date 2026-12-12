use std::sync::Arc;

use orch_runtime::{LaunchSpec, RuntimeError, RuntimeProcessId};

use super::boot::connect_supervisor_with_retry;
use super::guard::SpawnGuard;
use super::model::FirecrackerBackend;
use crate::api::{FirecrackerApiClient, MachineConfig};
use crate::jail::SessionLayout;
use crate::portforward::FirecrackerPortForwardManager;
use crate::process::{FirecrackerProcess, FirecrackerProcessInit};
use crate::rootfs::create_sparse_drive;
use crate::vsock::SupervisorRequest;

impl FirecrackerBackend {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn spawn_inside_layout(
        &self,
        id: RuntimeProcessId,
        vm_id: &str,
        layout: &SessionLayout,
        cid: u32,
        machine_config: MachineConfig,
        exec_request: SupervisorRequest,
        spec: &LaunchSpec,
        guard: &mut SpawnGuard,
    ) -> Result<Arc<FirecrackerProcess>, RuntimeError> {
        let boot_assets = self.prepare_boot_assets(layout, spec).await?;
        let has_scratch = if let Some(scratch_mib) = self.config.scratch_size_mib {
            create_sparse_drive(&layout.scratch_host, scratch_mib).await?;
            true
        } else {
            false
        };
        let has_workspace = self.stage_workspace_drive(layout, spec).await?;
        if let Some(jailer) = &self.config.jailer {
            layout.apply_jail_ownership(jailer, has_scratch, has_workspace)?;
        }

        let (tap, firewall_handle) = self.setup_network(vm_id, spec, guard).await?;
        let command = layout.build_command(&self.config)?;
        let spawned = self
            .launcher
            .launch(&command, layout, self.config.socket_ready_timeout)
            .await?;
        guard.child = Some(spawned.child);

        self.configure_and_boot_vmm(
            layout,
            cid,
            machine_config,
            &boot_assets,
            has_scratch,
            has_workspace,
            tap.as_ref(),
        )
        .await?;

        let child_ref = guard
            .child
            .as_mut()
            .ok_or_else(|| RuntimeError::Backend("missing spawned Firecracker child".to_owned()))?;
        let supervisor = Arc::new(
            connect_supervisor_with_retry(
                &layout.vsock_uds_host,
                self.config.vsock.supervisor_port,
                child_ref,
                self.config.socket_ready_timeout,
            )
            .await?,
        );
        supervisor.send(&exec_request).await?;

        let port_forwarder = if spec.published_ports.is_empty() {
            None
        } else {
            let mgr = FirecrackerPortForwardManager::start(
                layout.vsock_uds_host.clone(),
                self.config.vsock.port_forward_port,
                &spec.published_ports,
            )
            .await?;
            guard.port_forwarder = Some(mgr);
            guard.port_forwarder.take()
        };

        let child = guard
            .child
            .take()
            .ok_or_else(|| RuntimeError::Backend("missing spawned Firecracker child".to_owned()))?;
        Ok(FirecrackerProcess::new(FirecrackerProcessInit {
            id,
            vm_id: vm_id.to_owned(),
            pid: spawned.pid,
            start_time_ticks: spawned.start_time_ticks,
            layout: layout.clone(),
            cid,
            tap_name: tap.map(|item| item.host_dev_name),
            firewall_handle,
            port_forwarder,
            api: FirecrackerApiClient::new(&layout.api_socket_host),
            supervisor,
            child,
            shutdown_grace: self.config.shutdown_grace,
        }))
    }
}
