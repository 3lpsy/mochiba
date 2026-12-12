use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_tools::AgentToolKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum AgentToolRpcRequest {
    ListTools,
    CallTool {
        tool: AgentToolKind,
        #[serde(default)]
        arguments: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToolRpcResponse {
    Tools { tools: Vec<AgentToolKind> },
    CallResult { is_error: bool, content: Value },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolTokenRefreshResponse {
    pub token: String,
    pub expires_at_unix_seconds: u64,
}

impl std::fmt::Debug for AgentToolTokenRefreshResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentToolTokenRefreshResponse")
            .field("token", &"[REDACTED]")
            .field("expires_at_unix_seconds", &self.expires_at_unix_seconds)
            .finish()
    }
}
