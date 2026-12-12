use std::collections::BTreeSet;

use gatehouse_wire::{
    AcpAgentDescriptor, ProfileId, RuntimeBackend, RuntimeCapability, RuntimeReport,
};
use serde::Serialize;

use crate::data::common::{CLOCK_EPOCH_SECS, Catalog, Document, profile_id};
use crate::data::machine_reports::runtime_report_for;

#[derive(Debug, Clone, Serialize)]
#[allow(clippy::struct_excessive_bools)] // Matches the machine catalog DTO flags.
pub struct Machine {
    pub runtime_backend: Option<RuntimeBackend>,
    pub runtime_report: Option<RuntimeReport>,
    pub id: String,
    pub profile_id: ProfileId,
    pub is_revoked: bool,
    pub is_draining: bool,
    pub last_heartbeat: u64,
    pub capacity: u32,
    pub capabilities: BTreeSet<RuntimeCapability>,
    pub workspace_git_origins: BTreeSet<String>,
    pub is_workspace_git_credentials_available: bool,
    pub is_workspace_git_ssh_known_hosts_available: bool,
    pub supports_staged_git_workspaces: bool,
    pub shared_storage_ids: BTreeSet<String>,
    pub acp_agents: Vec<AcpAgentDescriptor>,
}

pub fn machines_catalog(populated: bool) -> Catalog<Machine> {
    if !populated {
        return Catalog {
            items: Vec::new(),
            next: None,
        };
    }
    Catalog {
        items: vec![
            machine_doc("worker-alpha", 2, RuntimeBackend::Podman, 6, 8, true, true),
            machine_doc(
                "worker-beta",
                1,
                RuntimeBackend::Firemage,
                4,
                14,
                true,
                true,
            ),
            machine_doc(
                "worker-k3s",
                1,
                RuntimeBackend::Kubernetes,
                8,
                12,
                true,
                true,
            ),
            machine_doc("worker-kvm", 1, RuntimeBackend::Libvirt, 2, 19, true, true),
            machine_doc(
                "worker-gamma",
                1,
                RuntimeBackend::Firecracker,
                4,
                18,
                true,
                true,
            ),
            machine_doc("worker-bwrap", 1, RuntimeBackend::Bwrap, 6, 10, true, true),
        ],
        next: None,
    }
}

/// Catalog variant whose primary orchestrator omits `Pty` and `NetworkIsolation`.
pub fn machines_catalog_without_pty_or_isolation() -> Catalog<Machine> {
    Catalog {
        items: vec![
            machine_doc(
                "worker-alpha",
                2,
                RuntimeBackend::Podman,
                6,
                8,
                false,
                false,
            ),
            machine_doc(
                "worker-k3s",
                1,
                RuntimeBackend::Kubernetes,
                8,
                12,
                false,
                false,
            ),
        ],
        next: None,
    }
}

#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn machine_doc(
    id: &str,
    revision: u64,
    backend: RuntimeBackend,
    capacity: u32,
    age_secs: u64,
    network_iso: bool,
    has_pty: bool,
) -> Document<Machine> {
    let mut capabilities = match backend {
        RuntimeBackend::Kubernetes | RuntimeBackend::Libvirt => BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
        ]),
        RuntimeBackend::Firecracker => BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
        ]),
        RuntimeBackend::Podman | RuntimeBackend::Docker => BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::SecretIsolation,
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
        ]),
        RuntimeBackend::Bwrap => BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::SecretIsolation,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
            RuntimeCapability::GitSshProxy,
        ]),
        _ => BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::SecretIsolation,
        ]),
    };
    if has_pty {
        capabilities.insert(RuntimeCapability::Pty);
    }
    if network_iso {
        capabilities.insert(RuntimeCapability::NetworkIsolation);
    }
    let runtime_report = runtime_report_for(backend, &capabilities);
    let acp_agents = match id {
        "worker-alpha" => vec![
            AcpAgentDescriptor {
                id: "cursor".to_owned(),
                label: "Cursor Agent".to_owned(),
            },
            AcpAgentDescriptor {
                id: "kiro".to_owned(),
                label: "Kiro CLI".to_owned(),
            },
        ],
        "worker-beta" => vec![AcpAgentDescriptor {
            id: "cursor".to_owned(),
            label: "Cursor Agent".to_owned(),
        }],
        _ => Vec::new(),
    };
    Document {
        id: id.to_owned(),
        revision,
        value: Machine {
            runtime_backend: Some(backend),
            runtime_report: Some(runtime_report),
            id: id.to_owned(),
            profile_id: profile_id(),
            is_revoked: false,
            is_draining: false,
            last_heartbeat: CLOCK_EPOCH_SECS.saturating_sub(age_secs),
            capacity,
            capabilities,
            workspace_git_origins: BTreeSet::from(["https://git.example.invalid".to_owned()]),
            is_workspace_git_credentials_available: true,
            is_workspace_git_ssh_known_hosts_available: false,
            supports_staged_git_workspaces: true,
            shared_storage_ids: BTreeSet::new(),
            acp_agents,
        },
    }
}
