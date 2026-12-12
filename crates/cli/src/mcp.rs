use std::path::PathBuf;

use clap::Args;

/// Non-secret configuration for the stdio MCP bridge (`gatehouse mcp-bridge`).
#[derive(Debug, Clone, Default, Args)]
pub struct McpBridgeArgs {
    /// Gatehouse HTTP/HTTPS base endpoint (or `MOCHIBA_MCP_ENDPOINT`).
    #[arg(long)]
    pub endpoint: Option<String>,
    /// Orchestrator Unix domain socket path (or `MOCHIBA_MCP_SOCKET`).
    #[arg(long)]
    pub socket: Option<PathBuf>,
    /// Custom CA bundle PEM for HTTPS endpoints (or `MOCHIBA_MCP_CA_FILE`).
    #[arg(long)]
    pub ca_file: Option<PathBuf>,
    /// Mode-0600 file containing the session bearer token (default: `MOCHIBA_MCP_TOKEN`).
    #[arg(long)]
    pub token_file: Option<PathBuf>,
    /// Generic newline-delimited JSON-RPC stdio shim forwarding to a host UDS/loopback proxy.
    #[arg(long, default_value_t = false)]
    pub raw_proxy: bool,
    /// Governed stdio MCP child wrapper reading non-secret JSON config from `--config-env`.
    #[arg(long, default_value_t = false)]
    pub stdio_proxy: bool,
    /// Governed HTTPS/SSE MCP wrapper for remote VM/K8s runtimes reading config from `--config-env`.
    #[arg(long, default_value_t = false)]
    pub http_proxy: bool,
    /// Environment variable name holding the loopback proxy URL for `--raw-proxy`.
    #[arg(long)]
    pub upstream_env: Option<String>,
    /// Environment variable name holding the ephemeral bearer token for `--raw-proxy`.
    #[arg(long)]
    pub token_env: Option<String>,
    /// Environment variable name holding non-secret JSON config for `--stdio-proxy` or `--http-proxy`.
    #[arg(long)]
    pub config_env: Option<String>,
}
