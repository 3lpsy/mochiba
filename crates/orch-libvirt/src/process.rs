use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use bytes::Bytes;
use orch_runtime::{
    ProcessEndpoint, ProcessExit, PtySession, PtySpec, PublishedPort, RuntimeError,
    RuntimeProcessId,
};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::portforward::{LibvirtPortForwardManager, PortStreams, PortWaiters};
use crate::pty::{LibvirtPtySession, PtyOutputs, PtyWaiters};
use crate::pump::pump_supervisor_events;
use crate::runner::{CommandRunner, is_missing_domain, is_not_running_domain, virsh_args};
use crate::supervisor::{SupervisorStream, SupervisorWriter};

const STREAM_CHANNEL_CAPACITY: usize = 64;
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) struct LibvirtProcess {
    pub(crate) id: RuntimeProcessId,
    pub(crate) domain_name: String,
    pub(crate) domain_uuid: Uuid,
    pub(crate) artifact_dir: PathBuf,
    pub(crate) nwfilter_name: Option<String>,
    pub(crate) endpoints: Vec<ProcessEndpoint>,
    port_forward: Option<LibvirtPortForwardManager>,
    pub(crate) writer: Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
    pty_waiters: PtyWaiters,
    pty_outputs: PtyOutputs,
    pub(crate) stdout_rx: Mutex<mpsc::Receiver<Bytes>>,
    pub(crate) stderr_rx: Mutex<mpsc::Receiver<Bytes>>,
    pub(crate) exit_rx: watch::Receiver<Option<ProcessExit>>,
    runner: Arc<dyn CommandRunner>,
    virsh_executable: String,
    connection_uri: String,
    pump_task: StdMutex<Option<JoinHandle<()>>>,
}

pub(crate) struct LibvirtProcessSpec {
    pub id: RuntimeProcessId,
    pub domain_name: String,
    pub domain_uuid: Uuid,
    pub artifact_dir: PathBuf,
    pub nwfilter_name: Option<String>,
    pub published_ports: Vec<PublishedPort>,
    pub stream: SupervisorStream,
    pub runner: Arc<dyn CommandRunner>,
    pub virsh_executable: String,
    pub connection_uri: String,
}

impl LibvirtProcess {
    pub(crate) async fn new(spec: LibvirtProcessSpec) -> Result<Arc<Self>, RuntimeError> {
        let (stdout_tx, stdout_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let (stderr_tx, stderr_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let (exit_tx, exit_rx) = watch::channel(None);
        let writer = Arc::new(Mutex::new(Some(spec.stream.writer)));
        let pty_waiters: PtyWaiters = Arc::new(Mutex::new(BTreeMap::new()));
        let pty_outputs: PtyOutputs = Arc::new(Mutex::new(BTreeMap::new()));
        let port_waiters: PortWaiters = Arc::new(Mutex::new(BTreeMap::new()));
        let port_streams: PortStreams = Arc::new(Mutex::new(BTreeMap::new()));

        let pump = tokio::spawn(pump_supervisor_events(
            spec.stream.reader,
            Arc::clone(&writer),
            stdout_tx,
            stderr_tx,
            exit_tx,
            Arc::clone(&pty_waiters),
            Arc::clone(&pty_outputs),
            Arc::clone(&port_waiters),
            Arc::clone(&port_streams),
        ));

        let (endpoints, port_forward) = if spec.published_ports.is_empty() {
            (Vec::new(), None)
        } else {
            let mgr = LibvirtPortForwardManager::start(
                &spec.published_ports,
                Arc::clone(&writer),
                port_waiters,
                port_streams,
            )
            .await?;
            let eps = mgr.endpoints.clone();
            (eps, Some(mgr))
        };

        Ok(Arc::new(Self {
            id: spec.id,
            domain_name: spec.domain_name,
            domain_uuid: spec.domain_uuid,
            artifact_dir: spec.artifact_dir,
            nwfilter_name: spec.nwfilter_name,
            endpoints,
            port_forward,
            writer,
            pty_waiters,
            pty_outputs,
            stdout_rx: Mutex::new(stdout_rx),
            stderr_rx: Mutex::new(stderr_rx),
            exit_rx,
            runner: spec.runner,
            virsh_executable: spec.virsh_executable,
            connection_uri: spec.connection_uri,
            pump_task: StdMutex::new(Some(pump)),
        }))
    }

    pub(crate) fn inspect_cached(&self) -> Option<ProcessExit> {
        *self.exit_rx.borrow()
    }

    pub(crate) fn domain_uuid(&self) -> Uuid {
        self.domain_uuid
    }

    pub(crate) fn nwfilter_name(&self) -> Option<&str> {
        self.nwfilter_name.as_deref()
    }

    pub(crate) async fn open_pty(
        &self,
        spec: PtySpec,
    ) -> Result<Arc<dyn PtySession>, RuntimeError> {
        let session = LibvirtPtySession::open(
            Arc::clone(&self.writer),
            Arc::clone(&self.pty_waiters),
            Arc::clone(&self.pty_outputs),
            spec,
        )
        .await?;
        Ok(session)
    }

    pub(crate) fn abort_pump(&self) {
        if let Some(pf) = &self.port_forward {
            pf.abort();
        }
        if let Ok(mut guard) = self.pump_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }

    pub(crate) async fn virsh_action(&self, subcommand: &str) -> Result<(), RuntimeError> {
        let uuid_str = self.domain_uuid.to_string();
        let args = virsh_args(&self.connection_uri, &[subcommand, &uuid_str]);
        let output = self
            .runner
            .run(&self.virsh_executable, &args, None, SIGNAL_TIMEOUT)
            .await?;
        if output.is_success()
            || is_missing_domain(&output.stderr)
            || is_not_running_domain(&output.stderr)
        {
            Ok(())
        } else {
            Err(RuntimeError::Backend(format!(
                "virsh {subcommand} rejected for libvirt domain"
            )))
        }
    }
}

impl Drop for LibvirtProcess {
    fn drop(&mut self) {
        self.abort_pump();
    }
}
