use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, ProcessInspection, ProcessSignal,
    RunningProcess, RuntimeError, RuntimeIdentity, RuntimeProcessId,
};
use tokio::sync::Mutex;

use crate::ProcessScript;
use crate::process::ScriptedProcess;

pub struct ScriptedBackend {
    kind: BackendKind,
    capabilities: BTreeSet<RuntimeCapability>,
    is_host_identity_mapped: bool,
    replay_template: Option<Vec<ProcessScript>>,
    scripts: Mutex<VecDeque<ProcessScript>>,
    specs: Mutex<Vec<LaunchSpec>>,
    processes: Mutex<BTreeMap<RuntimeProcessId, Arc<ScriptedProcess>>>,
    next_sequence: AtomicUsize,
}

impl ScriptedBackend {
    pub fn new(kind: BackendKind, scripts: impl IntoIterator<Item = ProcessScript>) -> Self {
        Self {
            kind,
            capabilities: BTreeSet::new(),
            is_host_identity_mapped: matches!(kind, BackendKind::Local | BackendKind::Firemage),
            replay_template: None,
            scripts: Mutex::new(scripts.into_iter().collect()),
            specs: Mutex::new(Vec::new()),
            processes: Mutex::new(BTreeMap::new()),
            next_sequence: AtomicUsize::new(1),
        }
    }

    /// Create a backend that replays the given script sequence deterministically from the start
    /// whenever exhausted or explicitly reset.
    pub fn replay(kind: BackendKind, scripts: impl IntoIterator<Item = ProcessScript>) -> Self {
        let template: Vec<ProcessScript> = scripts.into_iter().collect();
        let queue = VecDeque::from(template.clone());
        Self {
            kind,
            capabilities: BTreeSet::new(),
            is_host_identity_mapped: matches!(kind, BackendKind::Local | BackendKind::Firemage),
            replay_template: Some(template),
            scripts: Mutex::new(queue),
            specs: Mutex::new(Vec::new()),
            processes: Mutex::new(BTreeMap::new()),
            next_sequence: AtomicUsize::new(1),
        }
    }

    /// Configure the exact set of capabilities advertised and enforced by this scripted backend.
    #[must_use]
    pub fn with_capabilities(
        mut self,
        capabilities: impl IntoIterator<Item = RuntimeCapability>,
    ) -> Self {
        self.capabilities = capabilities.into_iter().collect();
        self
    }

    /// Control whether this scripted backend reports a verified host UID/GID mapping.
    #[must_use]
    pub fn with_host_identity_mapping(mut self, is_mapped: bool) -> Self {
        self.is_host_identity_mapped = is_mapped;
        self
    }

    /// Rewind a replay-enabled backend back to the first scripted process.
    pub async fn reset_replay(&self) {
        if let Some(template) = &self.replay_template {
            *self.scripts.lock().await = VecDeque::from(template.clone());
        }
    }

    pub async fn specs(&self) -> Vec<LaunchSpec> {
        self.specs.lock().await.clone()
    }

    pub async fn writes(&self, process_id: &RuntimeProcessId) -> Option<Vec<Vec<u8>>> {
        let process = self.processes.lock().await.get(process_id).cloned();
        match process {
            Some(process) => Some(process.writes().await),
            None => None,
        }
    }

    pub async fn signals(&self, process_id: &RuntimeProcessId) -> Option<Vec<ProcessSignal>> {
        let process = self.processes.lock().await.get(process_id).cloned();
        match process {
            Some(process) => Some(process.signals().await),
            None => None,
        }
    }
}

#[async_trait]
impl ExecutionBackend for ScriptedBackend {
    fn kind(&self) -> BackendKind {
        self.kind
    }

    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        self.capabilities.clone()
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        if !self.is_host_identity_mapped {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            Ok(Some(match identity {
                RuntimeIdentity::Current => HostIdentity::current(),
                RuntimeIdentity::Unix { uid, gid, .. } => HostIdentity {
                    uid: *uid,
                    gid: *gid,
                },
            }))
        }
        #[cfg(not(unix))]
        {
            let _ = identity;
            Ok(None)
        }
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        let script = {
            let mut scripts = self.scripts.lock().await;
            if scripts.is_empty()
                && let Some(template) = &self.replay_template
            {
                scripts.extend(template.iter().cloned());
            }
            scripts
                .pop_front()
                .ok_or_else(|| RuntimeError::Backend("no scripted process remains".to_owned()))?
        };
        self.specs.lock().await.push(spec);
        if let Some(failure) = script.spawn_failure {
            return Err(failure.into_runtime_error());
        }
        let sequence = self.next_sequence.fetch_add(1, Ordering::SeqCst);
        let id = RuntimeProcessId::parse(format!("scripted:{sequence}"))?;
        let process = Arc::new(ScriptedProcess::new(id.clone(), script));
        self.processes.lock().await.insert(id, process.clone());
        Ok(process)
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        let process = self.processes.lock().await.get(process_id).cloned();
        match process {
            Some(process) => match process.observed_exit().await {
                Some(exit) => Ok(ProcessInspection::Exited(exit)),
                None => Ok(ProcessInspection::Running),
            },
            None => Ok(ProcessInspection::Missing),
        }
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        if let Some(process) = self.processes.lock().await.remove(process_id) {
            process.signal(ProcessSignal::Kill).await?;
        }
        Ok(())
    }
}
