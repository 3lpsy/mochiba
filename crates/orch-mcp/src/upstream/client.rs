use async_trait::async_trait;
use gatehouse_wire::{AgentToolKind, AgentToolRpcResponse};
use serde_json::Value;

use crate::McpError;

/// Abstract upstream invoked by the MCP server to query live authorized tools and execute them.
#[async_trait]
pub trait AgentToolUpstream: Send + Sync {
    async fn list_tools(&self) -> Result<Vec<AgentToolKind>, McpError>;
    async fn call_tool(
        &self,
        tool: AgentToolKind,
        arguments: Value,
    ) -> Result<AgentToolRpcResponse, McpError>;
}
