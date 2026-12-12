use crate::WorkerTemplate;
use gatehouse_wire::ProfileId;
use serde::{Deserialize, Serialize};

/// An API-managed template. It borrows the provisioner backend of a file template, so the
/// trust root (host paths, binaries, provider credentials) stays in the operator's file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StoredWorkerTemplate {
    pub id: String,
    pub base_template_id: String,
    pub profile_id: ProfileId,
    pub capacity: u16,
    pub lifetime_seconds: u64,
    /// The orchestrator TOML a file template names with `worker_config_file`.
    pub worker_config: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerTemplateSource {
    /// Declared in the `--worker-templates` file; read-only through the API.
    Static,
    Stored,
}

/// One template as administrators read and write it. `revision` and `value` are null for a file
/// template; `summary` is null while a stored template cannot be built on its current base.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct WorkerTemplateRecord {
    pub revision: Option<u64>,
    pub value: Option<StoredWorkerTemplate>,
    pub source: WorkerTemplateSource,
    pub read_only: bool,
    /// False once the base is gone from the operator's file; the record stays readable and deletable.
    pub is_base_available: bool,
    pub summary: Option<WorkerTemplate>,
}
