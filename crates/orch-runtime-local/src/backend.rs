use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::Stdio;
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, NetworkPolicy,
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessInspection, PtySession, PtySpec,
    RunningProcess, RuntimeError, RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::config::LocalBackendConfig;
use crate::platform::configure_command;
use crate::process::LocalProcess;
use crate::reconcile::{
    DEFAULT_RECONCILIATION_GRACE, capture_local_identity, reconcile_local_process,
};

pub struct LocalBackend {
    config: LocalBackendConfig,
    reconciliation_grace: Duration,
    processes: Mutex<BTreeMap<RuntimeProcessId, Weak<LocalProcess>>>,
}

impl LocalBackend {
    pub fn new(config: LocalBackendConfig) -> Self {
        Self {
            config,
            reconciliation_grace: DEFAULT_RECONCILIATION_GRACE,
            processes: Mutex::new(BTreeMap::new()),
        }
    }

    #[must_use]
    pub fn with_reconciliation_grace(mut self, grace: Duration) -> Self {
        self.reconciliation_grace = grace;
        self
    }
}

#[async_trait]
impl ExecutionBackend for LocalBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Local
    }

    fn capabilities(&self) -> std::collections::BTreeSet<gatehouse_wire::RuntimeCapability> {
        [
            gatehouse_wire::RuntimeCapability::ProcessExecution,
            gatehouse_wire::RuntimeCapability::Pty,
        ]
        .into_iter()
        .collect()
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        spec.ensure_valid()?;
        ensure_local_spec(spec)?;
        self.config.ensure_identity_allowed(&spec.identity)?;
        if !spec.required_capabilities.is_subset(&self.capabilities()) {
            return Err(RuntimeError::Unsupported(
                "required local runtime capability",
            ));
        }
        Ok(())
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.config.ensure_identity_allowed(identity)?;
        Ok(crate::platform::host_identity(identity))
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        orch_runtime::prepare_auth_files(&spec)?;

        let mut command = Command::new(&spec.executable);
        command
            .args(&spec.arguments)
            .current_dir(&spec.working_directory)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        for (name, value) in spec.environment.iter() {
            command.env(name, value.expose());
        }
        configure_command(&mut command, spec.identity, &spec.resource_limits)?;
        let child = command
            .spawn()
            .map_err(|error| RuntimeError::io("spawn local process", error))?;
        let pid = child
            .id()
            .ok_or_else(|| RuntimeError::Backend("spawned process has no ID".to_owned()))?;
        let id = RuntimeProcessId::parse(format!("local:{pid}"))?;
        let identity = capture_local_identity(pid);
        let endpoints = spec
            .published_ports
            .into_iter()
            .map(|port| ProcessEndpoint {
                name: port.name,
                address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port.container_port),
            })
            .collect();
        let process = LocalProcess::new(id.clone(), pid, identity, endpoints, child)?;
        self.processes
            .lock()
            .await
            .insert(id, Arc::downgrade(&process));
        Ok(process)
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        let process = self
            .processes
            .lock()
            .await
            .get(process_id)
            .and_then(Weak::upgrade);
        let Some(process) = process else {
            return Ok(ProcessInspection::Missing);
        };
        Ok(match process.inspect().await? {
            Some(exit) => ProcessInspection::Exited(exit),
            None => ProcessInspection::Running,
        })
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let process = self
            .processes
            .lock()
            .await
            .remove(process_id)
            .and_then(|process| process.upgrade());
        if let Some(process) = process {
            process.destroy().await?;
        }
        Ok(())
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        spec.ensure_valid()?;
        self.config.ensure_identity_allowed(&spec.identity)?;
        let terminal = orch_terminal::Terminal::open_command(
            &spec.working_directory,
            &spec.home_directory,
            &spec.identity,
            spec.columns,
            spec.rows,
            spec.command.as_deref(),
        )
        .map_err(|error| RuntimeError::io("spawn local pty", error))?;
        Ok(Arc::new(terminal))
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        identity.ensure_valid()?;
        let PersistedRuntimeIdentity::Local {
            pid,
            pgid: process_group,
            start_time_ticks,
        } = identity
        else {
            return Err(RuntimeError::invalid(
                "runtime_identity",
                "expected local process identity",
            ));
        };
        if process_id.as_str() != format!("local:{pid}") {
            return Err(RuntimeError::invalid(
                "process_id",
                "does not match persisted local PID",
            ));
        }
        reconcile_local_process(
            *pid,
            *process_group,
            *start_time_ticks,
            self.reconciliation_grace,
        )
        .await
    }
}

fn ensure_local_spec(spec: &LaunchSpec) -> Result<(), RuntimeError> {
    if spec.container_image.is_some() || !spec.mounts.is_empty() {
        return Err(RuntimeError::invalid(
            "container",
            "container images and mounts cannot be used by the local backend",
        ));
    }
    if spec.network != NetworkPolicy::Outbound {
        return Err(RuntimeError::Unsupported(
            "local network-policy enforcement",
        ));
    }
    if spec.resource_limits.cpu_cores.is_some() {
        return Err(RuntimeError::Unsupported("local CPU-rate limits"));
    }
    Ok(())
}
