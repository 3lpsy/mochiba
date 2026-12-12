use gatehouse_wire::StartSessionEnvelope;
use serde::Deserialize;

#[derive(Clone)]
pub struct WorkspaceStart {
    pub id: String,
    pub revision: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartWorkspaceRequest {
    pub expected_revision: u64,
    pub envelope: StartSessionEnvelope,
    pub account_id: Option<String>,
    #[serde(default)]
    pub credentials: Vec<gatehouse_vault::LeaseRequest>,
}
