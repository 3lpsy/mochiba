use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, LaunchSpec, PersistedRuntimeIdentity, ProcessInspection,
    PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeProcessId, RuntimeReconcileOutcome,
};
use uuid::Uuid;

use super::boot::{build_exec_request, resolve_machine_config};
use super::guard::SpawnGuard;
use super::model::FirecrackerBackend;
use crate::api::FirecrackerApiClient;
use crate::jail::{SessionLayout, cleanup_artifact_dir, ensure_vm_id};
use crate::pty::FirecrackerPtySession;
use crate::reconcile::reconcile_firecracker_vm;

const PROCESS_ID_PREFIX: &str = "fc:";

#[async_trait]
impl ExecutionBackend for FirecrackerBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Firecracker
    }

    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        self.advertised_capabilities()
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        self.ensure_launch_supported(spec)
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_launch_supported(&spec)?;
        let machine_config = resolve_machine_config(&self.config, &spec)?;
        let exec_request = build_exec_request(&spec)?;
        let vm_id = format!("gatehouse-fc-{}", Uuid::now_v7().simple());
        let id = RuntimeProcessId::parse(format!("{PROCESS_ID_PREFIX}{vm_id}"))?;
        let layout = SessionLayout::create(&self.config, &vm_id)?;
        let mut guard = SpawnGuard {
            state_dir: self.config.state_dir.clone(),
            artifact_dir: layout.artifact_dir.clone(),
            cids: Arc::clone(&self.cids),
            cid: None,
            tap_manager: self.tap_manager.clone(),
            tap_name: None,
            network_enforcer: self.network_enforcer.clone(),
            firewall_handle: None,
            port_forwarder: None,
            child: None,
            armed: true,
        };
        let cid = match self.cids.allocate() {
            Ok(cid) => {
                guard.cid = Some(cid);
                cid
            }
            Err(error) => {
                guard.rollback().await;
                return Err(error);
            }
        };

        let launch_result = self
            .spawn_inside_layout(
                id.clone(),
                &vm_id,
                &layout,
                cid,
                machine_config,
                exec_request,
                &spec,
                &mut guard,
            )
            .await;

        match launch_result {
            Ok(process) => {
                guard.disarm();
                self.processes.lock().await.insert(id, Arc::clone(&process));
                tracing::info!(vm_id = %vm_id, cid, "started Firecracker microVM session");
                Ok(process as Arc<dyn RunningProcess>)
            }
            Err(error) => {
                tracing::warn!(vm_id = %vm_id, cid, "rolling back failed Firecracker microVM launch");
                guard.rollback().await;
                Err(error)
            }
        }
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        spec.ensure_valid()?;
        if !self.config.is_guest_pty_enabled {
            return Err(RuntimeError::Unsupported("Firecracker guest PTY"));
        }
        let process = self
            .processes
            .lock()
            .await
            .get(&spec.process_id)
            .cloned()
            .ok_or_else(|| {
                RuntimeError::ProcessUnavailable("Firecracker microVM is not active".into())
            })?;
        let pty = FirecrackerPtySession::open(process.supervisor(), &spec).await?;
        Ok(pty as Arc<dyn PtySession>)
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        if let Some(process) = self.processes.lock().await.get(process_id).cloned() {
            return process.inspect_live().await;
        }
        let vm_id = parse_vm_id(process_id)?;
        let socket_path = SessionLayout::api_socket_path_for(&self.config, vm_id)?;
        if socket_path.exists() {
            let api = FirecrackerApiClient::new(socket_path).with_timeout(Duration::from_secs(2));
            if let Ok(info) = api.instance_info().await
                && info.state.eq_ignore_ascii_case("running")
            {
                return Ok(ProcessInspection::Running);
            }
        }
        Ok(ProcessInspection::Missing)
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let vm_id = parse_vm_id(process_id)?;
        let tracked = self.processes.lock().await.remove(process_id);
        if let Some(process) = tracked {
            process.shutdown_port_forwarder();
            let stop_result = process.stop_vmm().await;
            let fw_result = match (process.firewall_handle(), &self.network_enforcer) {
                (Some(handle), Some(enforcer)) => enforcer.remove(handle).await,
                _ => Ok(()),
            };
            if let Some(tap_name) = process.tap_name()
                && let Some(manager) = &self.tap_manager
            {
                let _ = manager.release(tap_name).await;
            }
            self.cids.release(process.cid());
            let cleanup_result =
                cleanup_artifact_dir(&self.config.state_dir, &process.layout().artifact_dir);
            tracing::info!(vm_id = %vm_id, "destroyed Firecracker microVM session");
            return stop_result.and(fw_result).and(cleanup_result);
        }
        let artifact_dir = SessionLayout::artifact_dir_for(&self.config, vm_id)?;
        cleanup_artifact_dir(&self.config.state_dir, &artifact_dir)
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        let expected_vm_id = parse_vm_id(process_id)?;
        let expected_artifact_dir = SessionLayout::artifact_dir_for(&self.config, expected_vm_id)?;
        reconcile_firecracker_vm(
            &self.config.state_dir,
            expected_vm_id,
            &expected_artifact_dir,
            identity,
            self.tap_manager.as_deref(),
            self.network_enforcer.as_deref(),
            self.config.shutdown_grace,
        )
        .await
    }
}

fn parse_vm_id(process_id: &RuntimeProcessId) -> Result<&str, RuntimeError> {
    let vm_id = process_id
        .as_str()
        .strip_prefix(PROCESS_ID_PREFIX)
        .ok_or_else(|| RuntimeError::invalid("process_id", "is not a Firecracker process"))?;
    ensure_vm_id(vm_id)?;
    Ok(vm_id)
}
