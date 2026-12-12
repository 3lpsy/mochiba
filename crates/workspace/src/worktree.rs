use gatehouse_wire::{ProfileId, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWorktree {
    pub id: SessionId,
    pub profile_id: ProfileId,
    pub branch: String,
    pub base: Option<String>,
}
