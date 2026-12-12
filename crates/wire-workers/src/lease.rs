use gatehouse_wire::{ActorId, ProfileId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRequest {
    #[serde(default)]
    pub session_id: Option<gatehouse_wire::SessionId>,
    pub template_id: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerLeaseState {
    Provisioning,
    Enrolling,
    Ready,
    Releasing,
    Released,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct WorkerLease {
    #[serde(default)]
    pub session_id: Option<gatehouse_wire::SessionId>,
    pub id: Uuid,
    pub owner: ActorId,
    pub template_id: String,
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub expires_at: u64,
    pub state: WorkerLeaseState,
}
