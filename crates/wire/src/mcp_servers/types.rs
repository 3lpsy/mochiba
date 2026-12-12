use serde::{Deserialize, Serialize};

use crate::CredentialLease;

pub const RESERVED_MCP_SERVER_ID: &str = "mochiba";
pub const MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE: usize = 32;
pub const MAX_MCP_ID_BYTES: usize = 64;
pub const MAX_MCP_NAME_BYTES: usize = 128;
pub const MAX_MCP_DESCRIPTION_BYTES: usize = 512;
pub const MAX_MCP_COMMAND_BYTES: usize = 1_024;
pub const MAX_MCP_STDIO_ARGS: usize = 64;
pub const MAX_MCP_STDIO_ARG_BYTES: usize = 1_024;
pub const MAX_MCP_STDIO_TOTAL_ARG_BYTES: usize = 8_192;
pub const MAX_MCP_URL_BYTES: usize = 2_048;
pub const MAX_MCP_CREDENTIAL_BINDINGS: usize = 16;
pub const MAX_MCP_HEADER_NAME_BYTES: usize = 128;
pub const MAX_MCP_HEADER_PREFIX_BYTES: usize = 64;
pub const MAX_MCP_TOOL_FILTER_ENTRIES: usize = 256;
pub const MAX_MCP_TOOL_NAME_BYTES: usize = 128;
pub const MIN_MCP_TIMEOUT_SECONDS: u32 = 1;
pub const MAX_MCP_TIMEOUT_SECONDS: u32 = 300;
pub const DEFAULT_MCP_TIMEOUT_SECONDS: u32 = 30;

pub const fn default_mcp_timeout_seconds() -> u32 {
    DEFAULT_MCP_TIMEOUT_SECONDS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExternalMcpTransport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    StreamableHttp {
        url: String,
    },
    Sse {
        url: String,
    },
}

impl ExternalMcpTransport {
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::StreamableHttp { .. } => "streamable_http",
            Self::Sse { .. } => "sse",
        }
    }

    pub const fn is_stdio(&self) -> bool {
        matches!(self, Self::Stdio { .. })
    }

    pub const fn is_network(&self) -> bool {
        matches!(self, Self::StreamableHttp { .. } | Self::Sse { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpEnvCredentialBinding {
    pub env_name: String,
    pub credential_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpHeaderCredentialBinding {
    pub header_name: String,
    pub credential_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_prefix: Option<String>,
}

/// Admin-managed external MCP catalog entry (metadata and Vault credential references only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalMcpServer {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub transport: ExternalMcpTransport,
    #[serde(default)]
    pub env_credentials: Vec<McpEnvCredentialBinding>,
    #[serde(default)]
    pub header_credentials: Vec<McpHeaderCredentialBinding>,
    pub enabled: bool,
    pub approved: bool,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    #[serde(default = "default_mcp_timeout_seconds")]
    pub timeout_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalMcpEnvLease {
    pub env_name: String,
    pub lease: CredentialLease,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalMcpHeaderLease {
    pub header_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_prefix: Option<String>,
    pub lease: CredentialLease,
}

/// Assignment-level launch descriptor carrying only public metadata and short-lived Vault leases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalMcpLaunchDescriptor {
    pub id: String,
    pub transport: ExternalMcpTransport,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_leases: Vec<ExternalMcpEnvLease>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header_leases: Vec<ExternalMcpHeaderLease>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied_tools: Vec<String>,
    #[serde(default = "default_mcp_timeout_seconds")]
    pub timeout_seconds: u32,
}
