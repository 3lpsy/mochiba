use gatehouse_wire::{EnsureValid, RequestId, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartGoal {
    pub id: RequestId,
    pub objective: String,
    pub condition: String,
    pub max_turns: u16,
    pub max_minutes: u16,
}
impl StartGoal {
    pub fn is_valid(&self) -> bool {
        self.id.ensure_valid().is_ok()
            && [self.objective.as_str(), self.condition.as_str()]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 4096 && !s.contains('\0'))
            && (1..=64).contains(&self.max_turns)
            && (1..=1440).contains(&self.max_minutes)
    }
    pub fn completion_marker(&self) -> String {
        format!("MOCHIBA_GOAL_COMPLETE {}", self.id)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Completed,
    Canceled,
    TurnLimit,
    Expired,
    Blocked,
}
impl GoalStatus {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Active | Self::Paused)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Canceled => "Canceled",
            Self::TurnLimit => "Turn limit reached",
            Self::Expired => "Time limit reached",
            Self::Blocked => "Blocked",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadGoal {
    pub session_id: SessionId,
    pub request: StartGoal,
    pub status: GoalStatus,
    pub turns: u16,
    pub expires_at: u64,
    pub detail: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalAction {
    Pause,
    Resume,
    Complete,
    Cancel,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalControl {
    pub id: RequestId,
    pub action: GoalAction,
}
