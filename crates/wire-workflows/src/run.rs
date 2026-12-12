use crate::WorkflowTrigger;
use gatehouse_wire::{RequestId, SessionId, TurnId};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Canceled,
}
impl WorkflowStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Canceled)
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Canceled => "Canceled",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepEvidence {
    pub index: usize,
    pub session: SessionId,
    pub turn: TurnId,
    pub sent_at: u64,
    pub finished_at: Option<u64>,
    pub success: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: RequestId,
    pub workflow: RequestId,
    pub name: String,
    pub steps: Vec<String>,
    pub status: WorkflowStatus,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub session: SessionId,
    pub evidence: Vec<StepEvidence>,
    pub detail: Option<String>,
    #[serde(default)]
    pub trigger: WorkflowTrigger,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowPause {
    pub is_paused: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowArchive {
    pub is_archived: bool,
}
