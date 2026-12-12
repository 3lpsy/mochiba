use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, NetworkPolicy,
    PersistedRuntimeIdentity, ProcessInspection, ProcessSignal, PtySession, PtySpec,
    RunningProcess, RuntimeError, RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};

use super::inspection::{inspect_container, reconcile_container};
use super::model::DockerBackend;
use super::network::cleanup_isolated_network;
use super::spawn::container_name;
use crate::pty::build_exec_pty_args;

#[async_trait]
impl ExecutionBackend for DockerBackend {
    fn kind(&self) -> BackendKind {
        self.kind
    }

    fn capabilities(&self) -> std::collections::BTreeSet<RuntimeCapability> {
        let mut caps = std::collections::BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::Pty,
        ]);
        if self.enforcer.as_ref().is_some_and(|e| e.is_verified())
            && self.network_isolation_verified.load(Ordering::SeqCst)
        {
            caps.insert(RuntimeCapability::NetworkIsolation);
        }
        caps
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        spec.ensure_valid()?;
        if !spec.required_capabilities.is_subset(&self.capabilities()) {
            return Err(RuntimeError::Unsupported(
                "required Docker runtime capability",
            ));
        }
        match spec.network {
            NetworkPolicy::Loopback => {
                return Err(RuntimeError::Unsupported(
                    "Docker loopback-only network policy",
                ));
            }
            NetworkPolicy::Policy => {
                if !self
                    .capabilities()
                    .contains(&RuntimeCapability::NetworkIsolation)
                    || spec.network_isolation.is_none()
                {
                    return Err(RuntimeError::Unsupported(
                        "Docker policy network requires verified network isolation",
                    ));
                }
            }
            NetworkPolicy::None | NetworkPolicy::Outbound => {}
        }
        Ok(())
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.resolve_host_identity(identity).await
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.spawn_container(spec).await
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        if let Some(process) = self
            .processes
            .lock()
            .await
            .get(process_id)
            .and_then(std::sync::Weak::upgrade)
        {
            return Ok(match process.inspect().await? {
                Some(exit) => ProcessInspection::Exited(exit),
                None => ProcessInspection::Running,
            });
        }
        inspect_container(self, container_name(process_id, self.prefix())?).await
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        if let Some(ptys) = self.active_ptys.lock().await.remove(process_id) {
            for pty in ptys.into_iter().filter_map(|weak| weak.upgrade()) {
                let _ = pty.close().await;
            }
        }
        if let Some(process) = self
            .processes
            .lock()
            .await
            .remove(process_id)
            .and_then(|process| process.upgrade())
        {
            let _ = process.signal(ProcessSignal::Kill).await;
        }
        let remove_result = self
            .remove_container(container_name(process_id, self.prefix())?)
            .await;
        let net_result = if let Some(net) = self.active_networks.lock().await.remove(process_id) {
            cleanup_isolated_network(self, Some(&net.network_name), Some(&net.firewall_handle))
                .await
        } else {
            Ok(())
        };
        remove_result?;
        net_result
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        spec.ensure_valid()?;
        let name = container_name(&spec.process_id, self.prefix())?;
        let is_tracked = self
            .processes
            .lock()
            .await
            .get(&spec.process_id)
            .and_then(std::sync::Weak::upgrade)
            .is_some();
        if !is_tracked {
            return Err(RuntimeError::Unsupported(
                "container PTY requires an active tracked container",
            ));
        }
        let args = build_exec_pty_args(name, &spec)?;
        let session = self
            .pty_launcher
            .launch(&self.config.executable, &args, spec.columns, spec.rows)
            .await?;
        let mut active = self.active_ptys.lock().await;
        let entry = active.entry(spec.process_id).or_default();
        entry.retain(|weak| weak.strong_count() > 0);
        entry.push(Arc::downgrade(&session));
        Ok(session)
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        let name = container_name(process_id, self.prefix())?;
        reconcile_container(self, name, identity).await
    }
}
