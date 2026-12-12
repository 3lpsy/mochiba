use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId,
};
use tokio::process::Child;
use tokio::sync::{mpsc, watch};

use super::vmm::{VmmControl, spawn_vmm_reaper};
use crate::api::FirecrackerApiClient;
use crate::jail::SessionLayout;
use crate::portforward::FirecrackerPortForwardManager;
use crate::vsock::SupervisorClient;

/// Live Firecracker microVM and guest supervisor handle implementing `RunningProcess`.
pub(crate) struct FirecrackerProcess {
    pub(super) id: RuntimeProcessId,
    pub(super) vm_id: String,
    pub(super) pid: u32,
    pub(super) start_time_ticks: Option<u64>,
    pub(super) layout: SessionLayout,
    pub(super) cid: u32,
    pub(super) tap_name: Option<String>,
    pub(super) firewall_handle: Option<String>,
    pub(super) endpoints: Vec<ProcessEndpoint>,
    pub(super) port_forwarder: Option<FirecrackerPortForwardManager>,
    pub(super) api: FirecrackerApiClient,
    pub(super) supervisor: Arc<SupervisorClient>,
    pub(super) vmm_control_tx: mpsc::Sender<VmmControl>,
    pub(super) vmm_exit_rx: watch::Receiver<Option<ProcessExit>>,
    pub(super) shutdown_grace: Duration,
}

pub(crate) struct FirecrackerProcessInit {
    pub id: RuntimeProcessId,
    pub vm_id: String,
    pub pid: u32,
    pub start_time_ticks: Option<u64>,
    pub layout: SessionLayout,
    pub cid: u32,
    pub tap_name: Option<String>,
    pub firewall_handle: Option<String>,
    pub port_forwarder: Option<FirecrackerPortForwardManager>,
    pub api: FirecrackerApiClient,
    pub supervisor: Arc<SupervisorClient>,
    pub child: Child,
    pub shutdown_grace: Duration,
}

impl FirecrackerProcess {
    pub(crate) fn new(init: FirecrackerProcessInit) -> Arc<Self> {
        let (vmm_control_tx, vmm_exit_rx) =
            spawn_vmm_reaper(init.child, init.pid, init.start_time_ticks);
        let endpoints = init
            .port_forwarder
            .as_ref()
            .map(|mgr| mgr.endpoints().to_vec())
            .unwrap_or_default();
        Arc::new(Self {
            id: init.id,
            vm_id: init.vm_id,
            pid: init.pid,
            start_time_ticks: init.start_time_ticks,
            layout: init.layout,
            cid: init.cid,
            tap_name: init.tap_name,
            firewall_handle: init.firewall_handle,
            endpoints,
            port_forwarder: init.port_forwarder,
            api: init.api,
            supervisor: init.supervisor,
            vmm_control_tx,
            vmm_exit_rx,
            shutdown_grace: init.shutdown_grace,
        })
    }

    pub(crate) fn cid(&self) -> u32 {
        self.cid
    }

    pub(crate) fn tap_name(&self) -> Option<&str> {
        self.tap_name.as_deref()
    }

    pub(crate) fn firewall_handle(&self) -> Option<&str> {
        self.firewall_handle.as_deref()
    }

    pub(crate) fn supervisor(&self) -> Arc<SupervisorClient> {
        Arc::clone(&self.supervisor)
    }

    pub(crate) fn shutdown_port_forwarder(&self) {
        if let Some(forwarder) = &self.port_forwarder {
            forwarder.shutdown();
        }
    }

    pub(crate) fn layout(&self) -> &SessionLayout {
        &self.layout
    }
}

#[async_trait]
impl RunningProcess for FirecrackerProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        PersistedRuntimeIdentity::FirecrackerVm {
            vm_id: self.vm_id.clone(),
            pid: self.pid,
            start_time_ticks: self.start_time_ticks,
            api_socket: self.layout.api_socket_host.to_string_lossy().into_owned(),
            artifact_dir: self.layout.artifact_dir.to_string_lossy().into_owned(),
            tap_name: self.tap_name.clone(),
            firewall_handle: self.firewall_handle.clone(),
        }
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        self.supervisor.write_stdin(bytes).await
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        self.supervisor.close_stdin().await
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        self.supervisor.read_stdout().await
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        self.supervisor.read_stderr().await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        match signal {
            ProcessSignal::Suspend | ProcessSignal::Resume => {
                Err(RuntimeError::Unsupported("Firecracker process suspension"))
            }
            ProcessSignal::Interrupt => self.supervisor.send_signal(signal).await,
            ProcessSignal::Terminate => {
                if self.vmm_exit_rx.borrow().is_some() || self.supervisor.cached_exit().is_some() {
                    return Ok(());
                }
                let supervisor_result = self.supervisor.send_signal(signal).await;
                let api_result = self
                    .api
                    .clone()
                    .with_timeout(Duration::from_secs(2))
                    .send_ctrl_alt_del()
                    .await;
                if supervisor_result.is_ok() || api_result.is_ok() {
                    Ok(())
                } else {
                    let _ = self.vmm_control_tx.send(VmmControl::Terminate).await;
                    Ok(())
                }
            }
            ProcessSignal::Kill => {
                let _ = self.supervisor.send_signal(signal).await;
                self.supervisor.close_writer().await;
                let _ = self.vmm_control_tx.send(VmmControl::Kill).await;
                Ok(())
            }
        }
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        if let Some(exit) = self.supervisor.wait_exit().await? {
            return Ok(exit);
        }
        self.wait_vmm_exit().await
    }
}
