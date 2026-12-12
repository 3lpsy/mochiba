use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, ResourceLimits, RunningProcess, RuntimeError,
    RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};
use tokio::sync::Mutex;

use super::support::{ActiveSandbox, ensure_launch_supported};
use crate::config::BwrapBackendConfig;
use crate::platform::current_host_identity;
use crate::reconcile::reconcile_bwrap_sandbox;
use crate::runner::{BwrapCommandRunner, RealCommandRunner};

/// Rootless Linux bubblewrap (`bwrap`) + `pasta`/netns execution backend.
pub struct BwrapBackend {
    pub(super) config: BwrapBackendConfig,
    pub(super) runner: Arc<dyn BwrapCommandRunner>,
    pub(super) is_runtime_verified: AtomicBool,
    pub(super) is_disable_userns_supported: AtomicBool,
    pub(super) is_network_isolation_verified: AtomicBool,
    pub(super) active: Mutex<BTreeMap<RuntimeProcessId, ActiveSandbox>>,
    pub(super) outbound_ports: Arc<StdMutex<BTreeMap<u16, RuntimeProcessId>>>,
}

impl BwrapBackend {
    pub fn new(config: BwrapBackendConfig) -> Result<Self, RuntimeError> {
        Self::with_runner(config, Arc::new(RealCommandRunner))
    }

    pub(crate) fn with_runner(
        config: BwrapBackendConfig,
        runner: Arc<dyn BwrapCommandRunner>,
    ) -> Result<Self, RuntimeError> {
        config.ensure_valid()?;
        Ok(Self {
            config,
            runner,
            is_runtime_verified: AtomicBool::new(false),
            is_disable_userns_supported: AtomicBool::new(false),
            is_network_isolation_verified: AtomicBool::new(false),
            active: Mutex::new(BTreeMap::new()),
            outbound_ports: Arc::new(StdMutex::new(BTreeMap::new())),
        })
    }

    pub(super) fn resolve_net_bridge_executable(&self) -> Result<PathBuf, RuntimeError> {
        if let Some(exe) = &self.config.net_bridge_executable {
            return Ok(exe.clone());
        }
        std::env::current_exe().map_err(|e| RuntimeError::io("resolve gatehouse executable", e))
    }

    pub(super) fn effective_limits(&self, requested: &ResourceLimits) -> ResourceLimits {
        let memory_bytes = match (
            requested.memory_bytes,
            self.config
                .max_memory_mib
                .map(|m| m.saturating_mul(1_048_576)),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let pids = match (requested.pids, self.config.max_pids) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        ResourceLimits {
            memory_bytes,
            cpu_cores: None,
            pids,
        }
    }

    pub(super) fn reserve_outbound_ports(
        &self,
        process_id: &RuntimeProcessId,
        ports: &[u16],
    ) -> Result<(), RuntimeError> {
        if ports.is_empty() {
            return Ok(());
        }
        let mut table = self
            .outbound_ports
            .lock()
            .map_err(|_| RuntimeError::Backend("outbound port table lock poisoned".into()))?;
        for port in ports {
            if table.contains_key(port) {
                return Err(RuntimeError::Backend(format!(
                    "outbound published loopback port {port} is already in use by another sandbox"
                )));
            }
        }
        for &port in ports {
            table.insert(port, process_id.clone());
        }
        Ok(())
    }

    pub(super) fn release_outbound_ports(&self, ports: &[u16]) {
        if ports.is_empty() {
            return;
        }
        if let Ok(mut table) = self.outbound_ports.lock() {
            for port in ports {
                table.remove(port);
            }
        }
    }
}

#[async_trait]
impl ExecutionBackend for BwrapBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Bwrap
    }

    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::SecretIsolation,
        ]);
        if self.config.max_memory_mib.is_some() || self.config.max_pids.is_some() {
            caps.insert(RuntimeCapability::ResourceLimits);
        }
        if self.is_runtime_verified.load(Ordering::Acquire) {
            caps.insert(RuntimeCapability::Pty);
        }
        if self.is_network_isolation_verified.load(Ordering::Acquire) {
            caps.insert(RuntimeCapability::NetworkIsolation);
        }
        caps
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        ensure_launch_supported(
            &self.config,
            &self.capabilities(),
            self.is_network_isolation_verified.load(Ordering::Acquire),
            spec,
        )
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        if *identity != RuntimeIdentity::Current {
            return Err(RuntimeError::Unsupported(
                "bubblewrap supports only RuntimeIdentity::Current",
            ));
        }
        Ok(current_host_identity())
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.spawn_sandbox(spec).await
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        let entry = self.active.lock().await.get(process_id).cloned();
        let Some(entry) = entry else {
            return Ok(ProcessInspection::Missing);
        };
        match entry.process.inspect() {
            Some(exit) => Ok(ProcessInspection::Exited(exit)),
            None => Ok(ProcessInspection::Running),
        }
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let entry = self.active.lock().await.remove(process_id);
        let Some(entry) = entry else {
            return Ok(());
        };
        let open_ptys: Vec<_> = entry
            .ptys
            .lock()
            .await
            .drain(..)
            .filter_map(|weak| weak.upgrade())
            .collect();
        for pty in open_ptys {
            let _ = pty.close().await;
        }
        let result = entry.process.destroy().await;
        self.release_outbound_ports(&entry.outbound_ports);
        result
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        self.spawn_pty_inner(spec).await
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        reconcile_bwrap_sandbox(
            &self.config.state_dir,
            process_id,
            identity,
            self.config.shutdown_grace,
        )
        .await
    }
}
