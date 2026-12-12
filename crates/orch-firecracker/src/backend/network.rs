use orch_network::EnforcementTarget;
use orch_runtime::{
    LaunchSpec, NetworkPolicy, RuntimeError, RuntimeIdentity, StagedWorkspaceInput,
};

use super::guard::SpawnGuard;
use super::model::FirecrackerBackend;
use crate::jail::SessionLayout;
use crate::tap::TapAllocation;

impl FirecrackerBackend {
    pub(super) async fn stage_workspace_drive(
        &self,
        layout: &SessionLayout,
        spec: &LaunchSpec,
    ) -> Result<bool, RuntimeError> {
        let Some(StagedWorkspaceInput::Directory { host_path }) = &spec.staged_workspace else {
            return Ok(false);
        };
        let owner = match spec.identity {
            RuntimeIdentity::Unix { uid, gid, .. } => (uid, gid),
            RuntimeIdentity::Current => (0, 0),
        };
        self.workspace_builder
            .build_workspace_ext4(
                host_path,
                &layout.workspace_host,
                u64::from(self.config.workspace_size_mib),
                owner,
            )
            .await?;
        Ok(true)
    }

    pub(super) async fn setup_network(
        &self,
        vm_id: &str,
        spec: &LaunchSpec,
        guard: &mut SpawnGuard,
    ) -> Result<(Option<TapAllocation>, Option<String>), RuntimeError> {
        if !matches!(
            spec.network,
            NetworkPolicy::Outbound | NetworkPolicy::Policy
        ) {
            return Ok((None, None));
        }
        let Some(manager) = &self.tap_manager else {
            return Ok((None, None));
        };
        let allocated = manager.allocate(vm_id).await?;
        guard.tap_name = Some(allocated.host_dev_name.clone());

        let firewall_handle = if spec.network == NetworkPolicy::Policy {
            let isolation = spec.network_isolation.as_ref().ok_or_else(|| {
                RuntimeError::invalid(
                    "network_isolation",
                    "NetworkPolicy::Policy requires a NetworkIsolationSpec",
                )
            })?;
            let enforcer = self
                .network_enforcer
                .as_ref()
                .ok_or(RuntimeError::Unsupported(
                    "Firecracker network enforcer not configured",
                ))?;
            // Apply per-TAP firewall rules strictly before InstanceStart.
            let applied = enforcer
                .apply(
                    &EnforcementTarget::TapInterface {
                        tap_name: allocated.host_dev_name.clone(),
                    },
                    isolation,
                )
                .await?;
            guard.firewall_handle = Some(applied.handle_id.clone());
            Some(applied.handle_id)
        } else {
            None
        };
        Ok((Some(allocated), firewall_handle))
    }
}
