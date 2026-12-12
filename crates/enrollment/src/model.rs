use gatehouse_wire::ProfileId;
use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MintEnrollment {
    pub machine_name: String,
    pub profile_id: ProfileId,
    pub requires_approval: bool,
}
#[derive(Serialize, Deserialize)]
pub struct Enrollment {
    pub machine_id: String,
    pub(crate) machine_name: String,
    pub(crate) profile_id: ProfileId,
    pub(crate) deployment_id: Option<String>,
    pub expires_at: u64,
    pub(crate) requires_approval: bool,
    pub(crate) approved: bool,
    pub(crate) csr: Option<String>,
    pub(crate) certificate: Option<String>,
}
