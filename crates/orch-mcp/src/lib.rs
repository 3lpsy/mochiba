//! MCP JSON-RPC 2.0 server, authenticated session bridge, and stdio proxy for agent tools.

mod error;
mod external;
mod protocol;
#[cfg(test)]
mod tests;
mod tools;
mod transport;
mod upstream;

pub use error::McpError;
pub use external::{
    DnsResolver, ExternalMcpProxyConfig, ExternalMcpProxyHandle, ExternalMcpUpstream,
    HttpProxyConfig, HttpProxyHeaderMapping, IpAllowCheck, McpToolFilter, PublicIpDnsResolver,
    RawProxyConfig, SseUpstream, StdioProxyConfig, StdioUpstream, StreamableHttpUpstream,
    SystemDnsResolver, build_safe_http_client, build_safe_http_client_with_ip_check,
    build_safe_sse_client, ensure_safe_stdio_command, ensure_same_origin_endpoint,
    ensure_single_jsonrpc_request, govern_request, serve_http_proxy_stdio, serve_raw_proxy_stdio,
    serve_stdio_proxy, start_external_loopback_proxy, start_external_uds_proxy,
};
pub use protocol::{
    JsonRpcError, JsonRpcRequest, JsonRpcResponse, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
    handle_jsonrpc_message,
};
pub use tools::{McpToolDefinition, tool_definition};
pub use transport::{
    SessionBridgeHandle, StdioBridgeConfig, serve_stdio, start_loopback_http_bridge,
    start_uds_http_bridge,
};
pub use upstream::{AgentToolUpstream, DirectGatehouseUpstream, TcpMcpUpstream, UdsUpstream};
