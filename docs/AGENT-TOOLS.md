# Mochiba MCP Agent Tools

Gatehouse exposes an authenticated, deny-by-default MCP tool bridge (`gatehouse mcp-bridge`) that lets authorized harness sessions inspect permitted sibling sessions, spawn child sessions, and launch on-demand (JIT) orchestrators without granting user API tokens or weakening sandbox boundaries.

## Architecture

- **Control plane (`mochiba-agent-tools-store`, `mochiba-agent-tools`)**: Owns live policy intersection, single-owner cross-session grants, spawn lineage, one-time mTLS token redemption, token refresh, ancestor-liveness verification, cascading descendant revocation, bounded rate limits, and metadata-only audit logging.
- **MCP server & stdio bridge (`mochiba-orch-mcp`)**: Implements JSON-RPC 2.0 / MCP (`initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`) with 256 KiB request and 64 KiB tool-result caps.
- **Runtime transport**:
  - `Local` and `Firemage`: orchestrator binds loopback HTTP (`127.0.0.1:0`) with constant-time Bearer auth and injects `MOCHIBA_MCP_TOKEN` (`EnvironmentValue::Secret`) and `MOCHIBA_MCP_UPSTREAM`.
  - `Docker`, `Podman`, and `Bubblewrap`: orchestrator binds `<host_home>/.mcp/bridge.sock` (`0o600`, chowned to container UID/GID after `prepare_home_identity` for containers) and injects `MOCHIBA_MCP_SOCKET=/home/agent/.mcp/bridge.sock`. Works under `--network none` / `--unshare-net` and read-only rootfs.
  - `Kubernetes`, `Libvirt`, and `Firecracker`: requires `NetworkPolicy::Outbound` and configured `agent_tools_endpoint` (fails closed otherwise). Stages `agent_tools_ca_file` into the per-session Kubernetes `v1/Secret` (`/var/run/mochiba/mcp-ca.pem`) or staged VM home (`/home/agent/.mochiba/mcp-ca.pem`) and rotates tokens in-memory via `POST /api/v1/agent-tools/refresh`.
- **Harness lockdown**: When disabled, Claude passes `--strict-mcp-config --mcp-config={"mcpServers":{}}`, Codex enforces `-c mcp_servers={}`, OpenCode sets `"mcp":{}`, and Antigravity sends `"mcpServers":[]`. When enabled, only the `mochiba` server is injected with zero secrets in argv or disk assignments.

## Available MCP Tools

| Tool | Capability (`AgentToolKind`) | Behavior |
| --- | --- | --- |
| `mochiba_list_sessions` | `list_sessions` | Lists only sessions currently authorized by scope or explicit grant. |
| `mochiba_read_session` | `read_session_transcript` | Paginated bounded transcript projection (up to 64 KiB + `next_sequence` cursor). |
| `mochiba_read_session_files` | `read_session_files` | Strictly read-only `list`, `stat`, and `read` via `FilesystemRequests` (64 KiB cap, 15s timeout). |
| `mochiba_send_session_message` | `send_session_message` | Dispatches a message or followup to another authorized session (never self) with agent provenance. |
| `mochiba_launch_session` | `launch_child_session` | Launches a child session on a registered orchestrator within profile, approval, workspace, and recursion caps. |
| `mochiba_launch_orchestrator_session` | `launch_jit_orchestrator` | Reserves a JIT worker lease (Kubernetes, Docker, Podman, libvirt, Firecracker, Firemage, SSH, AWS EC2, boat.dev, or external bridge), launches the child session, and releases leases automatically on failure or drop. Supports `wait_for_ready: false` for slow VM boots. |
| `mochiba_stop_session` | `stop_child_session` | Terminates a spawned descendant session and cascades token revocation across its subtree. |

## Policy, Grants, and Guardrails

1. **Profile ceiling (deny-by-default)**: Configured on the **Agent tools** tab in `/settings/profiles/{id}/edit` (`Profile.agent_tools`). `enabled` defaults to `false`.
2. **Per-session narrowing**: Running sessions may only narrow their profile ceiling via `PATCH /api/v1/sessions/{id}/agent-tools` or the Workbench **Tools** right-panel tab. Widening is rejected with `403 Forbidden`.
3. **Single-owner cross-session grants**: Both `CrossSessionScope` (`none`, `children_only`, `same_owner_same_profile`, `same_owner_any_profile`) and live `CrossSessionAccessGrant` records strictly require `source.owner_id == target.owner_id`, even when managed by an administrator. Permissions (`read_transcript`, `read_files`, `send_message`) are independent and immediately revocable from the **Tools** tab or `/settings/agent-tools`.
4. **Child privilege ceiling**: Spawned child `approval_policy` is capped to the strictest of parent policy, `max_child_approval_policy`, and target profile policies (`never < untrusted < on_request < on_failure < auto < full_access`). Child `allowed_actions` cannot exceed `parent ∩ target_profile`. Same-machine launches reject overlapping workspace paths.
5. **Hard limits**:
   - `max_spawn_depth`: default `1`, ceiling `5` (inherited and narrowed across descendants).
   - `max_active_children`: default `3`, ceiling `16`.
   - `max_total_spawns_per_session`: default `10`, ceiling `64` (global per-owner active spawned cap: `32`).
   - `max_calls_per_minute`: default `60`, ceiling `300`.
   - `tool_token_ttl_seconds`: default `900`, range `60..=3600`.
6. **Live revocation and metadata-only audit**: Every `tools/list`, `tools/call`, and `/refresh` verifies token validity, active session state, ancestor liveness up the spawn chain, user `auth_epoch`, and live policy. Audit records store only IDs, tool name, sanitized relative path, outcome, and latency, never prompts, transcripts, file contents, or secrets.

## Management HTTP API

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/api/v1/sessions/{id}/agent-tools` | Profile ceiling, session override, effective policy, spawn lineage, and active child count. |
| PATCH | `/api/v1/sessions/{id}/agent-tools` | Apply a narrowing-only `SessionAgentToolOverride`. |
| GET / POST | `/api/v1/sessions/{id}/agent-tools/grants` | List or create explicit same-owner cross-session grants. |
| DELETE | `/api/v1/sessions/{id}/agent-tools/grants/{target}` | Immediately revoke a cross-session grant. |
| GET | `/api/v1/sessions/{id}/agent-tools/children` | List spawned child sessions and JIT worker lease status. |
| GET | `/api/v1/sessions/{id}/agent-tools/audit?after=<cursor>` | Paginated newest-first metadata-only audit log. |
| GET | `/api/v1/agent-tools/grants?after=<cursor>` | Active cross-session grants visible to the authenticated user. |
| POST | `/api/v1/agent-tools/rpc` | Session-scoped agent-tool bearer endpoint (isolated from user tokens). |
| POST | `/api/v1/agent-tools/refresh` | Session-scoped bearer token refresh for direct-HTTPS bridges. |

## External MCP Server Catalog

In addition to the built-in `mochiba` bridge, administrators can register governed external MCP servers in `/settings/mcp-servers` and allowlist them per profile (`Profile.allowed_mcp_server_ids`). Profiles default to an empty allowlist, preserving strict empty MCP lockdown across Claude, Codex, OpenCode, Antigravity, and Generic ACP.

### Catalog Endpoints and Approval Lifecycle

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/api/v1/mcp-servers` | Admins list all catalog entries; non-admins see only enabled and approved servers allowlisted on their permitted profiles. |
| GET | `/api/v1/mcp-servers/{id}` | Fetch one visible external MCP server entry (metadata and Vault credential IDs only). |
| PUT | `/api/v1/mcp-servers/{id}` | Admin-only optimistic-revision create or update (`id` must match path, cannot be `mochiba` or `new`). New servers start unapproved; mutating transport, credential bindings, or widening tool filters resets `approved` to `false` until explicitly re-approved via `POST /approve`. |
| POST | `/api/v1/mcp-servers/{id}/approve` | Admin-only explicit approval or revocation (`{expected_revision, approved}`) after re-validating transport, SSRF safety, and Vault bindings. |
| DELETE | `/api/v1/mcp-servers/{id}` | Admin-only delete (`{expected_revision}`); returns `409 Conflict` while referenced by any profile. |

### Transports and Vault Credential Leases

- **Supported transports**:
  - `stdio`: clean absolute executable path (`<= 1024` bytes, no `..`, `.`, `//`, whitespace, or control chars) with bounded argument vectors (`<= 64` args, `<= 8192` total bytes) executed directly via `execve` without a shell.
  - `streamable_http`: public HTTPS URL supporting JSON and bounded `text/event-stream` responses with `Mcp-Session-Id` propagation.
  - `sse`: legacy MCP SSE stream whose initial `event: endpoint` URL must be HTTPS and exact same-origin (`scheme`, `host`, `port`) with the configured SSE URL before any `POST` is dispatched.
- **Vault `CredentialLease` bindings**:
  - Catalog records store only Vault `credential_id` references (zero raw secret values in documents, assignments, spool files, argv, or logs).
  - Credentials use `CredentialPurpose::McpServer` and recipient `mcp:<server_id>`, resolving both encrypted Vault secrets and external secret providers.
  - `stdio` bindings (`env_credentials`) validate portable POSIX variable names against a reserved runtime/loader/AI/bridge denylist (`HOME`, `PATH`, `LD_*`, `DYLD_*`, `MOCHIBA_MCP_*`, `MOCHIBA_EXT_MCP_*`, `ANTHROPIC_*`, `OPENAI_*`, `AWS_*`, etc.).
  - `streamable_http` / `sse` bindings (`header_credentials`) reject hop-by-hop headers and CR/LF injection, mapping each header name deterministically via `mcp_header_env_name` (`MCP_HEADER_<UPPER_SNAKE>`) into Vault `allowed_environment_names`.
  - Pre-lease snapshots are persisted on `SessionRecord` during `preparing` before minting short-lived (`<= 300s`) leases; any lease failure rolls back prepared workspaces cleanly.

### Governance Proxy, SSRF Defense, and Tool Filtering

- **Uniform host-isolated proxy (`orch-mcp` + `gatehouse mcp-bridge`)**:
  - `Local` and `Firemage`: host-side `ExternalMcpProxyHandle` wraps `Stdio`, `StreamableHttp`, and `Sse` upstreams behind loopback `127.0.0.1:0` with constant-time ephemeral bearer auth; harnesses speak stdio to `gatehouse mcp-bridge --raw-proxy` (`--no-proxy` loopback client) with zero Vault secrets or filter configs in harness env.
  - `Docker` and `Podman`: host-side `ExternalMcpProxyHandle` binds per-server mode-`0600` Unix domain sockets (`<host_home>/.mcp/ext-<index>.sock`), keeping Vault secrets and governance filters strictly on the host outside container memory and env.
  - `Stdio` child subprocesses run with `env_clear()` and only minimal safe runtime vars (`PATH`, `HOME`, `TMPDIR`, `LANG`, `TERM`) plus the bound target `env_name`s, preventing third-party MCP servers from inheriting `MOCHIBA_MCP_TOKEN` or provider API keys.
  - `Kubernetes`, `Libvirt`, and `Firecracker`: external MCP servers fail closed until isolated sidecar or host-proxy channels are available so Vault secrets never enter the shared harness environment.
- **SSRF, redirects, and `NetworkAccess` gating**:
  - Upstream HTTP/SSE clients disable 3xx redirects (`Policy::none()`) and use a zero-TOCTOU `PublicIpDnsResolver` that validates every resolved IP through `canonical_ip` + `is_public_ip` (blocking RFC 1918, loopback, link-local / cloud metadata `169.254.169.254`, CGNAT `100.64.0.0/10`, and non-global IPv6) plus session `NetworkPolicy` `deny` `Ip`/`Cidr` rules directly inside the dialer. Trailing-dot URLs are rejected.
  - `streamable_http` and `sse` servers fail closed under `NetworkAccess::Disabled` and `NetworkAccess::Loopback`, and must be statically permitted by the session's resolved egress policy under `NetworkAccess::Policy`.
- **Tool filtering, timeouts, and metadata-only audit**:
  - `allowed_tools` and `denied_tools` (up to `256` entries each) may overlap; runtime filtering strictly enforces **`denied_tools` precedence over `allowed_tools`** on both `tools/list` and `tools/call` (blocking disallowed calls with JSON-RPC `-32602` before contacting upstream).
  - `timeout_seconds` (`1..=300`, default `30`) bounds every upstream tool call.
  - Vault audit (`McpServerSaved`, `McpServerApproved`, `McpServerDeleted`, `McpServerInjected`) and proxy tool-call audit record only IDs, transport kind, tool name, outcome, and latency, never secret values, headers, arguments, or payloads.
  - All proxy handles and UDS sockets are explicitly shut down during launch rollback and in `finish_session` before session home cleanup.
