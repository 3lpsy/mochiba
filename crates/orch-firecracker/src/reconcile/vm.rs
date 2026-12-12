use std::path::Path;
use std::time::Duration;

use orch_network::NetworkEnforcer;
use orch_runtime::{PersistedRuntimeIdentity, RuntimeError, RuntimeReconcileOutcome};

#[cfg(target_os = "linux")]
use super::procfs::{
    is_verified_process_alive, read_proc_stat, reap_if_direct_child, send_signal_to_pid,
    wait_until_exited,
};
use crate::api::FirecrackerApiClient;
use crate::config::ensure_clean_absolute;
use crate::jail::cleanup_artifact_dir;
use crate::tap::TapManager;

struct CleanupContext<'a> {
    state_dir: &'a Path,
    artifact_dir: &'a Path,
    tap_name: Option<&'a str>,
    tap_manager: Option<&'a dyn TapManager>,
    firewall_handle: Option<&'a str>,
    network_enforcer: Option<&'a dyn NetworkEnforcer>,
}

impl CleanupContext<'_> {
    async fn cleanup(&self) -> Result<(), RuntimeError> {
        let fw_result = match (self.firewall_handle, self.network_enforcer) {
            (Some(handle), Some(enforcer)) => enforcer.remove(handle).await,
            _ => Ok(()),
        };
        if let (Some(tap), Some(manager)) = (self.tap_name, self.tap_manager) {
            let _ = manager.release(tap).await;
        }
        let artifact_result = cleanup_artifact_dir(self.state_dir, self.artifact_dir);
        fw_result.and(artifact_result)
    }
}

/// Reconcile a persisted Firecracker microVM after orchestrator restart.
/// Strictly binds `identity` to `expected_vm_id` and `state_dir`, verifies PID + start-time
/// before any signal, and cleans owned artifacts, firewall rules, and TAP devices.
pub(crate) async fn reconcile_firecracker_vm(
    state_dir: &Path,
    expected_vm_id: &str,
    expected_artifact_dir: &Path,
    identity: &PersistedRuntimeIdentity,
    tap_manager: Option<&dyn TapManager>,
    network_enforcer: Option<&dyn NetworkEnforcer>,
    grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    identity.ensure_valid()?;
    let PersistedRuntimeIdentity::FirecrackerVm {
        vm_id,
        pid,
        start_time_ticks,
        api_socket,
        artifact_dir,
        tap_name,
        firewall_handle,
    } = identity
    else {
        return Err(RuntimeError::invalid(
            "runtime_identity",
            "expected a Firecracker VM runtime identity",
        ));
    };

    if vm_id != expected_vm_id {
        return Err(RuntimeError::invalid(
            "runtime_identity.vm_id",
            "does not match the reconciled process_id",
        ));
    }
    let artifact_path = Path::new(artifact_dir);
    ensure_clean_absolute(artifact_path, "runtime_identity.artifact_dir")?;
    if artifact_path != expected_artifact_dir {
        return Err(RuntimeError::invalid(
            "runtime_identity.artifact_dir",
            "must match the expected Firecracker VM artifact directory",
        ));
    }
    let socket_path = Path::new(api_socket);
    ensure_clean_absolute(socket_path, "runtime_identity.api_socket")?;
    if !socket_path.starts_with(artifact_path) || socket_path == artifact_path {
        return Err(RuntimeError::invalid(
            "runtime_identity.api_socket",
            "must reside inside the VM artifact directory",
        ));
    }

    let cleanup = CleanupContext {
        state_dir,
        artifact_dir: artifact_path,
        tap_name: tap_name.as_deref(),
        tap_manager,
        firewall_handle: firewall_handle.as_deref(),
        network_enforcer,
    };
    let outcome = reconcile_verified_pid(
        expected_vm_id,
        *pid,
        *start_time_ticks,
        socket_path,
        &cleanup,
        grace,
    )
    .await?;

    tracing::info!(
        vm_id = %expected_vm_id,
        outcome = ?outcome,
        "reconciled persisted Firecracker microVM"
    );
    Ok(outcome)
}

#[cfg(target_os = "linux")]
async fn reconcile_verified_pid(
    vm_id: &str,
    pid: u32,
    start_time_ticks: Option<u64>,
    api_socket: &Path,
    cleanup: &CleanupContext<'_>,
    grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    use nix::sys::signal::Signal;

    let Some(expected_start) = start_time_ticks else {
        cleanup.cleanup().await?;
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    };
    if pid <= 1 || pid == std::process::id() {
        cleanup.cleanup().await?;
        return Ok(RuntimeReconcileOutcome::SkippedUnverified);
    }

    let stat = read_proc_stat(pid)
        .map_err(|error| RuntimeError::io("inspect persisted Firecracker PID", error))?;
    match stat {
        None => {
            cleanup.cleanup().await?;
            return Ok(RuntimeReconcileOutcome::AlreadyExited);
        }
        Some(actual) if actual.start_time_ticks != expected_start => {
            // PID was recycled by an unrelated process; never signal it, only clean our resources.
            tracing::warn!(
                vm_id = %vm_id,
                "skipping signal for recycled Firecracker PID; cleaning owned artifacts"
            );
            cleanup.cleanup().await?;
            return Ok(RuntimeReconcileOutcome::SkippedUnverified);
        }
        Some(actual) if matches!(actual.state, 'Z' | 'X') => {
            reap_if_direct_child(pid);
            cleanup.cleanup().await?;
            return Ok(RuntimeReconcileOutcome::AlreadyExited);
        }
        Some(_) => {}
    }

    if api_socket.exists() {
        let client = FirecrackerApiClient::new(api_socket).with_timeout(Duration::from_secs(2));
        let _ = client.send_ctrl_alt_del().await;
    }

    // Re-verify PID identity immediately before OS signaling to close the post-API TOCTOU window.
    if !is_verified_process_alive(pid, expected_start)? {
        reap_if_direct_child(pid);
        cleanup.cleanup().await?;
        return Ok(RuntimeReconcileOutcome::Terminated);
    }
    if !send_signal_to_pid(pid, Signal::SIGTERM)? {
        cleanup.cleanup().await?;
        return Ok(RuntimeReconcileOutcome::AlreadyExited);
    }
    if wait_until_exited(pid, expected_start, grace).await? {
        cleanup.cleanup().await?;
        return Ok(RuntimeReconcileOutcome::Terminated);
    }
    if is_verified_process_alive(pid, expected_start)? {
        let _ = send_signal_to_pid(pid, Signal::SIGKILL)?;
        let kill_wait = grace.max(Duration::from_secs(1));
        if !wait_until_exited(pid, expected_start, kill_wait).await? {
            return Err(RuntimeError::Timeout(
                "wait for Firecracker process reconciliation",
            ));
        }
    }
    cleanup.cleanup().await?;
    Ok(RuntimeReconcileOutcome::Terminated)
}

#[cfg(not(target_os = "linux"))]
async fn reconcile_verified_pid(
    _vm_id: &str,
    _pid: u32,
    _start_time_ticks: Option<u64>,
    _api_socket: &Path,
    _cleanup: &CleanupContext<'_>,
    _grace: Duration,
) -> Result<RuntimeReconcileOutcome, RuntimeError> {
    Ok(RuntimeReconcileOutcome::SkippedUnverified)
}
