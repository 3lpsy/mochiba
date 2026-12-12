use gatehouse_wire::{ActorId, ProfileId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub id: String,
    pub label: String,
    pub owner_id: ActorId,
    pub enabled: bool,
    pub allowed_profiles: BTreeSet<ProfileId>,
    #[serde(default)]
    pub access: WorkspaceAccess,
    pub source: WorkspaceSource,
    pub durability: Durability,
    pub placement: PlacementPolicy,
    #[serde(default)]
    pub transfer: TransferPolicy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceAccess {
    pub users: BTreeSet<ActorId>,
    pub teams: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspaceSource {
    Empty,
    Git {
        repository: String,
        reference: String,
        credential_id: Option<String>,
        acquisition: AcquisitionRoute,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ssh_known_hosts: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ca_pem: Option<String>,
    },
    LocalDirectory {
        machine_id: String,
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AcquisitionRoute {
    Orchestrator,
    Gatehouse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Durability {
    Scratch,
    Persistent,
    Borrowed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlacementPolicy {
    Orchestrator { machine_id: String },
    Eligible { machine_ids: BTreeSet<String> },
    SharedStorage { storage_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferPolicy {
    pub excludes: Vec<String>,
    pub honor_gitignore: bool,
    pub max_file_bytes: u64,
    pub max_snapshot_bytes: u64,
    pub large_files: LargeFileBehavior,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LargeFileBehavior {
    ExcludeWithReport,
    Reject,
}

impl Default for TransferPolicy {
    fn default() -> Self {
        Self {
            excludes: vec![".git/".into(), "node_modules/".into(), "target/".into()],
            honor_gitignore: true,
            max_file_bytes: 64 * 1024 * 1024,
            max_snapshot_bytes: 1024 * 1024 * 1024,
            large_files: LargeFileBehavior::ExcludeWithReport,
        }
    }
}

/// A placement is a physical copy or mount; sharing a definition never implies shared bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePlacement {
    pub id: String,
    pub workspace_id: String,
    pub machine_id: String,
    pub path: String,
    pub storage_id: Option<String>,
    pub generation: u64,
    pub checked_out_commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteWorkspace {
    pub expected_revision: u64,
    pub label: String,
}
