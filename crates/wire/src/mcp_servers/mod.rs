mod bindings;
mod launch_validation;
mod ssrf;
mod types;
mod validation;

#[cfg(test)]
mod tests;

pub use bindings::ensure_safe_stdio_command;
pub use ssrf::{canonical_ip, ensure_external_mcp_url_safe};
pub use types::{
    DEFAULT_MCP_TIMEOUT_SECONDS, ExternalMcpEnvLease, ExternalMcpHeaderLease,
    ExternalMcpLaunchDescriptor, ExternalMcpServer, ExternalMcpTransport,
    MAX_EXTERNAL_MCP_SERVERS_PER_PROFILE, MAX_MCP_COMMAND_BYTES, MAX_MCP_CREDENTIAL_BINDINGS,
    MAX_MCP_DESCRIPTION_BYTES, MAX_MCP_HEADER_NAME_BYTES, MAX_MCP_HEADER_PREFIX_BYTES,
    MAX_MCP_ID_BYTES, MAX_MCP_NAME_BYTES, MAX_MCP_STDIO_ARG_BYTES, MAX_MCP_STDIO_ARGS,
    MAX_MCP_STDIO_TOTAL_ARG_BYTES, MAX_MCP_TIMEOUT_SECONDS, MAX_MCP_TOOL_FILTER_ENTRIES,
    MAX_MCP_TOOL_NAME_BYTES, MAX_MCP_URL_BYTES, MIN_MCP_TIMEOUT_SECONDS, McpEnvCredentialBinding,
    McpHeaderCredentialBinding, RESERVED_MCP_SERVER_ID, default_mcp_timeout_seconds,
};
pub use validation::{
    is_reserved_mcp_env_name, is_reserved_runtime_env_name, is_valid_mcp_header_name,
    is_valid_mcp_server_id, is_valid_mcp_tool_name, is_valid_portable_env_name,
    mcp_header_env_name,
};
