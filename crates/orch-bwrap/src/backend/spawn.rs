use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use orch_runtime::{
    ExecutionBackend, LaunchSpec, NetworkPolicy, PersistedRuntimeIdentity, ResourceLimits,
    RunningProcess, RuntimeError, RuntimeProcessId,
};
use tokio::sync::Mutex;

use super::helpers::{
    SpawnRollbackGuard, collect_endpoints, create_private_dir, extract_egress_env,
    generate_sandbox_id, prepare_memfd, setup_pasta_pipes,
};
use super::lifecycle::BwrapBackend;
use super::support::ActiveSandbox;
use crate::args::{BwrapArgOptions, UdsBridgeBindSpec, build_bwrap_args, encode_secret_env_nul};
use crate::network::{PastaHandle, UdsEgressBridge, attach_pasta_helper};
use crate::platform::kill_process_group_if_present;
use crate::process::BwrapProcess;
use crate::runner::SpawnBwrapRequest;
use crate::seccomp::build_seccomp_bpf;

const INFO_FD_TIMEOUT: Duration = Duration::from_secs(10);

impl BwrapBackend {
    pub(super) async fn spawn_sandbox(
        &self,
        spec: LaunchSpec,
    ) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        orch_runtime::prepare_auth_files(&spec)?;

        let sandbox_id = generate_sandbox_id()?;
        let process_id = RuntimeProcessId::parse(format!("bwrap:{sandbox_id}"))?;
        let sandbox_state_dir = self.config.state_dir.join(&sandbox_id);
        create_private_dir(&self.config.state_dir)?;
        create_private_dir(&sandbox_state_dir)?;

        let mut guard =
            SpawnRollbackGuard::new(sandbox_state_dir.clone(), Arc::clone(&self.outbound_ports));

        let outbound_ports: Vec<u16> = if spec.network == NetworkPolicy::Outbound {
            spec.published_ports
                .iter()
                .map(|p| p.container_port)
                .collect()
        } else {
            Vec::new()
        };
        self.reserve_outbound_ports(&process_id, &outbound_ports)?;
        guard.record_ports(outbound_ports.clone());

        let limits = self.effective_limits(&spec.resource_limits);
        let (process, active) = self
            .spawn_inner(
                &sandbox_id,
                &process_id,
                &sandbox_state_dir,
                &spec,
                &limits,
                &outbound_ports,
                &mut guard,
            )
            .await?;

        self.active.lock().await.insert(process_id, active);
        guard.commit();
        Ok(process)
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    async fn spawn_inner(
        &self,
        sandbox_id: &str,
        process_id: &RuntimeProcessId,
        sandbox_state_dir: &Path,
        spec: &LaunchSpec,
        limits: &ResourceLimits,
        outbound_ports: &[u16],
        guard: &mut SpawnRollbackGuard,
    ) -> Result<(Arc<BwrapProcess>, ActiveSandbox), RuntimeError> {
        let mut keep_fds: Vec<OwnedFd> = Vec::new();
        let secret_args_fd = prepare_memfd(
            c"gh-bwrap-args",
            encode_secret_env_nul(&spec.environment),
            &mut keep_fds,
        )?;
        let seccomp_fd = match build_seccomp_bpf() {
            Some(bpf) => prepare_memfd(c"gh-bwrap-seccomp", bpf, &mut keep_fds)?,
            None => None,
        };

        let use_pasta = spec.network == NetworkPolicy::Policy && self.config.enable_pasta;
        let use_uds_bridge = spec.network == NetworkPolicy::Policy && !self.config.enable_pasta;

        let uds_bridge = if use_uds_bridge {
            let iso = spec
                .network_isolation
                .as_ref()
                .ok_or(RuntimeError::Unsupported(
                    "missing network isolation metadata",
                ))?;
            Some(UdsEgressBridge::start(sandbox_state_dir, iso, &spec.published_ports).await?)
        } else {
            None
        };

        let mut pasta_pipes = if use_pasta {
            Some(setup_pasta_pipes(&spec.published_ports, &mut keep_fds)?)
        } else {
            None
        };

        let uds_bind_spec = if let Some(bridge) = uds_bridge.as_ref() {
            let exe = self.resolve_net_bridge_executable()?;
            Some(UdsBridgeBindSpec {
                host_socket_dir: bridge.host_socket_dir().to_path_buf(),
                host_inbound_dir: bridge.host_inbound_dir().map(Path::to_path_buf),
                bridge_executable: exe,
                outbound_mappings: bridge.outbound_mappings().to_vec(),
                inbound_mappings: bridge.inbound_mappings().to_vec(),
            })
        } else {
            None
        };

        let options = BwrapArgOptions {
            is_pty: false,
            is_disable_userns_supported: self.is_disable_userns_supported.load(Ordering::Acquire),
            secret_args_fd,
            seccomp_fd,
            info_fd: pasta_pipes.as_ref().map(|p| p.info_raw),
            block_fd: pasta_pipes.as_ref().map(|p| p.block_raw),
            uds_bridge: uds_bind_spec,
            use_pasta,
        };
        let invocation = build_bwrap_args(&self.config, spec, &options)?;
        let mut spawned = self
            .runner
            .spawn_bwrap(SpawnBwrapRequest {
                program: self.config.bwrap_bin.clone(),
                args: invocation.into_args(),
                keep_fds,
                limits: limits.clone(),
            })
            .await?;
        guard.record_pgid(spawned.pgid);

        let (pasta_handle, pasta_forwards) = if let Some(pipes) = pasta_pipes.take() {
            let iso = spec
                .network_isolation
                .as_ref()
                .ok_or(RuntimeError::Unsupported(
                    "missing network isolation metadata",
                ))?;
            let pid_file = sandbox_state_dir.join("pasta.pid");
            match attach_pasta_helper(
                self.runner.as_ref(),
                &self.config.effective_pasta_bin(),
                iso,
                &pipes.forwards,
                &pid_file,
                pipes.info_read_fd,
                pipes.block_write_fd,
                INFO_FD_TIMEOUT,
            )
            .await
            {
                Ok(handle) => (Some(handle), pipes.forwards),
                Err(error) => {
                    let _ = kill_process_group_if_present(spawned.pgid);
                    let _ = spawned.child.start_kill();
                    let _ =
                        tokio::time::timeout(Duration::from_secs(2), spawned.child.wait()).await;
                    guard.clear_pgid();
                    return Err(error);
                }
            }
        } else {
            (None, Vec::new())
        };

        let endpoints = collect_endpoints(spec, uds_bridge.as_ref(), use_pasta, &pasta_forwards);
        let identity = PersistedRuntimeIdentity::Bwrap {
            sandbox_id: sandbox_id.to_owned(),
            pid: spawned.pid,
            pgid: spawned.pgid,
            start_time_ticks: spawned.start_time_ticks,
            pasta_pid: pasta_handle.as_ref().map(PastaHandle::pid),
            pasta_start_time_ticks: pasta_handle
                .as_ref()
                .and_then(PastaHandle::start_time_ticks),
            state_dir: sandbox_state_dir.to_string_lossy().into_owned(),
        };

        let uds_socket_dir = uds_bridge
            .as_ref()
            .map(|b| b.host_socket_dir().to_path_buf());
        let uds_outbound_mappings = uds_bridge
            .as_ref()
            .map(|b| b.outbound_mappings().to_vec())
            .unwrap_or_default();

        let process = BwrapProcess::new(
            process_id.clone(),
            spawned.pid,
            spawned.pgid,
            spawned.start_time_ticks,
            identity,
            endpoints,
            spawned.child,
            pasta_handle,
            uds_bridge,
            sandbox_state_dir.to_path_buf(),
        )?;

        let active = ActiveSandbox {
            process: Arc::clone(&process),
            sandbox_state_dir: sandbox_state_dir.to_path_buf(),
            mounts: spec.mounts.clone(),
            network: spec.network,
            network_isolation: spec.network_isolation.clone(),
            egress_env: extract_egress_env(&spec.environment),
            uds_socket_dir,
            uds_outbound_mappings,
            limits: limits.clone(),
            outbound_ports: outbound_ports.to_vec(),
            ptys: Arc::new(Mutex::new(Vec::new())),
        };
        Ok((process, active))
    }
}
