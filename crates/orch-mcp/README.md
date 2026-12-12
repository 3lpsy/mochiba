# mochiba-orch-mcp

Self-contained Rust MCP JSON-RPC 2.0 server, Streamable-HTTP/UDS session bridge,
and stdio client bridge (`gatehouse mcp-bridge`) for Mochiba's authorized agent tools.

Handles dynamic `tools/list` filtering, `tools/call` forwarding, constant-time bearer
authentication, Unix domain socket HTTP/1.1 transport via `hyper`/`hyper-util`, and
direct-HTTPS live token rotation via `/api/v1/agent-tools/refresh`.
