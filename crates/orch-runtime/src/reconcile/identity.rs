use serde::{Deserialize, Serialize};

use crate::RuntimeError;

/// Persisted OS, container, or VM identity used to reconcile a runtime across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersistedRuntimeIdentity {
    Local {
        pid: u32,
        pgid: u32,
        start_time_ticks: Option<u64>,
    },
    Container {
        container_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firewall_handle: Option<String>,
    },
    KubernetesPod {
        namespace: String,
        pod_name: String,
        pod_uid: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network_policy_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_secret_name: Option<String>,
    },
    LibvirtDomain {
        domain_name: String,
        domain_uuid: String,
        artifact_dir: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nwfilter_name: Option<String>,
    },
    FirecrackerVm {
        vm_id: String,
        pid: u32,
        start_time_ticks: Option<u64>,
        api_socket: String,
        artifact_dir: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tap_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firewall_handle: Option<String>,
    },
    Bwrap {
        sandbox_id: String,
        pid: u32,
        pgid: u32,
        start_time_ticks: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pasta_pid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pasta_start_time_ticks: Option<u64>,
        state_dir: String,
    },
    Opaque {
        process_id: String,
    },
}

impl PersistedRuntimeIdentity {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        super::validation::ensure_persisted_identity(self)
    }
}

/// Result of reconciling one previously persisted runtime during startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeReconcileOutcome {
    /// Verified orphaned runtime was terminated and cleaned up.
    Terminated,
    /// Persisted runtime was already stopped or absent.
    AlreadyExited,
    /// Identity could not be verified safely (for example, recycled PID), so no signal was sent.
    SkippedUnverified,
}
