use crate::{AcquisitionRoute, Durability, PlacementPolicy};
use gatehouse_wire::{ProfileId, RequestId};
use serde::{Deserialize, Serialize};

const fn default_durability() -> Durability {
    Durability::Persistent
}

const fn default_acquisition() -> AcquisitionRoute {
    AcquisitionRoute::Gatehouse
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneWorkspaceRequest {
    pub request_id: RequestId,
    pub connection_id: String,
    pub branch: String,
    #[serde(default)]
    pub label: Option<String>,
    pub profile_id: ProfileId,
    pub placement: PlacementPolicy,
    #[serde(default = "default_durability")]
    pub durability: Durability,
    #[serde(default = "default_acquisition")]
    pub acquisition: AcquisitionRoute,
}
