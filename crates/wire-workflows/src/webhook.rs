use gatehouse_wire::RequestId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkflowTrigger {
    #[default]
    Manual,
    Scheduled,
    Webhook {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        event: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowWebhookConfig {
    pub enabled: bool,
    pub secret_prefix: Option<String>,
    pub created_at: Option<u64>,
    pub rotated_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowWebhookSecretResponse {
    pub secret: String,
    pub secret_prefix: String,
    pub rotated_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowWebhookDelivery {
    pub id: RequestId,
    pub received_at: u64,
    pub event: Option<String>,
    pub delivery_id: Option<String>,
    pub status: String,
    pub run_id: Option<RequestId>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowWebhookTriggerResponse {
    pub accepted: bool,
    pub deduplicated: bool,
    pub run_id: Option<RequestId>,
    pub delivery_id: Option<String>,
}
