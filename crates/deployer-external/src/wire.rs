use deployer::DeployError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Outbound `POST /v1/workers` request body. Intentionally omits `Debug` so bootstrap tokens never log.
#[derive(Serialize)]
pub(crate) struct ProvisionRequest<'a> {
    pub(crate) lease_id: Uuid,
    pub(crate) machine_name: String,
    pub(crate) bootstrap: BootstrapPayload<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) provider_config: Option<&'a Value>,
}

/// Zero-secret worker bootstrap payload forwarded to the external provisioner.
#[derive(Serialize)]
pub(crate) struct BootstrapPayload<'a> {
    pub(crate) endpoint: &'a str,
    pub(crate) server_ca: &'a str,
    pub(crate) token: &'a str,
    pub(crate) orchestrator_config: &'a str,
}

/// Inbound `GET /v1/workers` response page.
#[derive(Deserialize)]
pub(crate) struct ListWorkersResponse {
    pub(crate) items: Vec<ManagedWorkerItem>,
    #[serde(default)]
    pub(crate) next: Option<String>,
}

/// Single managed worker record returned by `GET /v1/workers`.
#[derive(Deserialize)]
pub(crate) struct ManagedWorkerItem {
    pub(crate) lease_id: String,
}

/// Strictly parse a canonical lowercase hyphenated non-nil UUID from a bridge response.
pub(crate) fn parse_canonical_lease_id(raw: &str) -> Result<Uuid, DeployError> {
    if raw.len() != 36 {
        return Err(DeployError::Unavailable);
    }
    let id = Uuid::parse_str(raw).map_err(|_| DeployError::Unavailable)?;
    if id.is_nil() || id.to_string() != raw {
        return Err(DeployError::Unavailable);
    }
    Ok(id)
}
