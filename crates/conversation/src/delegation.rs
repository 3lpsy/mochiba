use crate::{AgentTarget, RestoreScope};
use gatehouse_wire::{RequestId, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildTarget {
    #[serde(default)]
    pub machine_id: Option<String>,
    #[serde(default)]
    pub worker_template_id: Option<String>,
    pub agent: Option<AgentTarget>,
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}
impl ChildTarget {
    pub fn label(&self) -> &str {
        self.machine_id
            .as_deref()
            .or(self.worker_template_id.as_deref())
            .unwrap_or("worker")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegateTask {
    pub id: RequestId,
    pub sequence: u64,
    pub prompt: String,
    pub scope: RestoreScope,
    pub is_review: bool,
    pub targets: Vec<ChildTarget>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildStatus {
    Queued,
    Running,
    Completed,
    Failed,
}
impl ChildStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegatedChild {
    pub session_id: SessionId,
    pub target: ChildTarget,
    pub status: ChildStatus,
    pub detail: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegatedRun {
    pub id: RequestId,
    pub source: SessionId,
    pub sequence: u64,
    pub prompt: String,
    pub is_review: bool,
    pub children: Vec<DelegatedChild>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegationPage {
    pub items: Vec<DelegatedRun>,
    pub next: Option<RequestId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChildOutputPage {
    pub text: String,
    pub next: Option<u64>,
}
