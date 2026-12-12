use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_network::NetworkEnforcer as _;
use orch_runtime::{
    BackendKind, ExecutionBackend, LaunchSpec, NetworkPolicy, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeProcessId,
    RuntimeReconcileOutcome,
};
use tokio::fs;
use uuid::Uuid;

use super::inspection::{destroy_domain, inspect_domain, reconcile_domain};
use super::model::{LibvirtBackend, domain_name_from_id};
use super::policy::{SpawnCleanupGuard, derived_nwfilter_name, ensure_launch_supported};

#[async_trait]
impl ExecutionBackend for LibvirtBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Libvirt
    }

    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
        ]);
        if self.config.is_guest_pty_enabled {
            caps.insert(RuntimeCapability::Pty);
        }
        if self.enforcer.is_verified() {
            caps.insert(RuntimeCapability::NetworkIsolation);
        }
        caps
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        ensure_launch_supported(self, spec)
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        self.ensure_state_dirs().await?;
        let domain_uuid = Uuid::now_v7();
        let short = domain_uuid.simple().to_string();
        let domain_name = format!("gatehouse-{short}");
        let managed_nwfilter =
            (spec.network == NetworkPolicy::Policy).then(|| format!("gatehouse-nwf-{short}"));
        let session_dir = self.session_dir(&domain_name);
        let mut dir_builder = fs::DirBuilder::new();
        dir_builder.mode(0o700);
        dir_builder
            .create(&session_dir)
            .await
            .map_err(|error| RuntimeError::io("create libvirt session directory", error))?;

        let mut guard = SpawnCleanupGuard {
            armed: true,
            config: self.config.clone(),
            runner: Arc::clone(&self.runner),
            domain_name: domain_name.clone(),
            domain_uuid,
            nwfilter_name: managed_nwfilter.clone(),
        };
        match self
            .spawn_inside_dir(
                &spec,
                &domain_name,
                domain_uuid,
                &session_dir,
                managed_nwfilter.as_deref(),
            )
            .await
        {
            Ok(process) => {
                guard.disarm();
                Ok(process)
            }
            Err(error) => {
                guard.disarm();
                let _ = destroy_domain(
                    self,
                    &domain_name,
                    Some(domain_uuid),
                    managed_nwfilter.as_deref(),
                )
                .await;
                Err(error)
            }
        }
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        let domain_name = domain_name_from_id(process_id)?;
        let expected_uuid = if let Some(process) = self
            .processes
            .lock()
            .await
            .get(process_id)
            .and_then(std::sync::Weak::upgrade)
        {
            if let Some(exit) = process.inspect_cached() {
                return Ok(ProcessInspection::Exited(exit));
            }
            Some(process.domain_uuid())
        } else {
            None
        };
        inspect_domain(self, domain_name, expected_uuid).await
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let domain_name = domain_name_from_id(process_id)?;
        // Keep tracked entry until destroy succeeds so transient errors remain retryable.
        let tracked = self
            .processes
            .lock()
            .await
            .get(process_id)
            .and_then(std::sync::Weak::upgrade);
        let (expected_uuid, nwfilter_name) = if let Some(process) = &tracked {
            process.abort_pump();
            (
                Some(process.domain_uuid()),
                process.nwfilter_name().map(str::to_owned),
            )
        } else {
            (None, derived_nwfilter_name(domain_name))
        };
        destroy_domain(self, domain_name, expected_uuid, nwfilter_name.as_deref()).await?;
        self.processes.lock().await.remove(process_id);
        Ok(())
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        if !self.config.is_guest_pty_enabled {
            return Err(RuntimeError::Unsupported("libvirt guest PTY"));
        }
        let process = self
            .processes
            .lock()
            .await
            .get(&spec.process_id)
            .and_then(std::sync::Weak::upgrade)
            .ok_or(RuntimeError::Unsupported(
                "libvirt PTY requires an active tracked domain",
            ))?;
        process.open_pty(spec).await
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        let domain_name = domain_name_from_id(process_id)?;
        reconcile_domain(self, domain_name, identity).await
    }
}
