# Providers and accounts

Execution profiles choose runtime policy and allowed harnesses. Providers identify
model services; accounts bind a provider to a vault credential and profile scope.
Several accounts may use the same provider and harness. Personal accounts are
visible only to their owner. Server accounts inherit the credential's current
user/team use grants; administration does not bypass credential use grants.

`GET /api/v1/providers` and `GET /api/v1/provider-accounts` return revisioned
records. Their `PUT /{id}` routes take `{expected_revision, value}`. Provider
changes require administration; account changes require personal ownership or
administration of a server-owned account. Ownership cannot be transferred by an
update. Existing profile and credential permissions are checked when saving.
Administrators read one record with `GET /{id}` and delete an unreferenced one with
`DELETE /{id}?expected_revision=N` ([reference](DECLARATIVE-API.md#providers)).

`GET /api/v1/provider-accounts/{id}/models` returns an authorized configured model
catalog with its source and whether account launch is supported. Models are
configured by the provider administrator, not inferred from a CLI version or
claimed to be live discovery. Empty catalogs permit a provider-default or opaque
model ID. OpenCode resolves an empty selection from the selected connected
provider at runtime and fails if that provider has no available model. Configured
models are advisory fallback catalogs, not model allowlists. Runtime discovery
may expose additional models.

`POST /api/v1/machines/{id}/sessions-with-provider` accepts `{envelope, account_id}`.
Gatehouse checks the provider, account, profile, harness and vault permissions,
then issues a short-lived credential lease through the existing authenticated worker
connection. It persists the selected account/provider revisions with the session.
`GET /api/v1/sessions/{id}/provider` exposes this attribution to the session owner.
A retry cannot silently select another account. Retirement prevents new launches;
already-delivered process credentials cannot be erased remotely by retiring a
catalog record. Credential grant revocation still governs new lease redemption.

Anthropic API, OpenAI API and OpenCode Zen key accounts use their respective
standard environment variables. Development defaults do not overwrite or mix
with an explicit selected API key, and Compose wrappers skip subscription auth
file copies for API-key launches. No secret values are stored in provider/account
records or returned by catalog routes.

Claude/Codex subscription accounts accept imported native auth JSON as encrypted
vault credentials with `purpose: harness_auth_file`, recipient `claude` or `codex`,
and the fixed `HARNESS_AUTH_FILE` delivery binding. That binding is not a process
environment variable. Import Claude's `.credentials.json` or Codex's `auth.json`,
then create an account referencing the credential. Different account entries can
reference different native logins under the same harness.

At launch, the worker redeems the selected credential and writes a private snapshot
to `.claude/.credentials.json` or `.codex/auth.json` inside the session home.
Local, Docker and Podman launches use the same fixed-path implementation. It
rejects symlinks, existing auth files, unsafe homes, and unsupported JSON shapes.
Auth contents never travel through process environment variables or CLI arguments.
Development API defaults and global auth mounts do not override the snapshot.

At launch, the worker records the SHA-256 digest and credential version of the
staged native auth file. After a turn completes and before session home cleanup
on exit, the worker checks whether the isolated auth file changed. If it did,
the worker reads the regular single-link file beneath `O_NOFOLLOW` directory
descriptors (rejecting symlinks, hard links, oversized files above 64 KiB, and
invalid JSON shapes), and sends the updated snapshot over the authenticated mTLS
`RefreshAuth` RPC bound to the session ID, credential ID, harness, and expected
credential version.

Gatehouse verifies that the authenticated machine owns the session, that the
session's `SessionProvider` binds the active account and subscription provider
to that credential, and that the session owner still holds permission to use the
credential. It updates the encrypted vault entry only when the stored credential
version matches `expected_version`, advancing the version while keeping account
references stable. Concurrent sessions that still hold an older version receive
a conflict and skip overwriting the newer refresh; no session silently falls
back to another account, and no secret value is returned or logged. Re-import a
new login snapshot in Settings whenever a refresh token itself expires.

Amazon Bedrock providers (`kind: bedrock`) configure `bedrock: {region, endpoint?}`
for Claude sessions. `region` must be a lowercase AWS region identifier such as
`us-east-1`, and `endpoint` is an optional HTTPS URL without credentials, query
parameters, or fragments. Region and endpoint lock once any account or typed
credential references the provider. Bedrock vault credentials use `ai.kind: bedrock`
with the fixed `BEDROCK_CREDENTIALS` delivery binding (`purpose: harness_environment`,
recipient `provider`) and accept either a Bedrock bearer token or structured AWS
credentials JSON (`{access_key_id, secret_access_key, session_token?}`). At launch,
Gatehouse supplies one coherent Claude environment bundle: `CLAUDE_CODE_USE_BEDROCK=1`,
`AWS_REGION`, optional `ANTHROPIC_BEDROCK_BASE_URL`, and either
`AWS_BEARER_TOKEN_BEDROCK` or `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, and
optional `AWS_SESSION_TOKEN`. Competing API keys, subscription auth files, and
host AWS profile variables are rejected.

These resources use the existing revisioned document store without changing its
physical database schema. Existing sessions remain valid and return null provider
attribution rather than inventing an account identity.

OpenAI API providers accept an optional `endpoint` for OpenAI-compatible services
such as LiteLLM. HTTP(S) URLs cannot include embedded credentials, query parameters
or fragments. Gatehouse never connects to these URLs; the worker receives typed
routing under its unchanged runtime network policy. Codex uses explicit app-server
provider configuration and the Responses wire API. OpenCode receives an inline
OpenAI-compatible provider configuration referencing its leased `OPENAI_API_KEY`.
Configured model IDs are canonical; Gatehouse qualifies OpenCode IDs and removes
that qualification for Claude/Codex. Custom services must support the selected
harness API protocol. See the [OpenCode configuration reference](https://opencode.ai/docs/config/).

AI credentials have an optional `ai` binding with `provider_id` and a typed
`kind`: `api_key`, `claude_subscription`, `codex_subscription`, `open_code_zen`,
or `bedrock`. New accounts require a matching typed credential. Existing untyped
credentials remain usable through their original account/provider binding, and
their encrypted metadata retains its original serialization. General Secrets
remain separate.

API providers can declare `endpoints`, a list of `{protocol, url}` connections.
Supported protocols are `anthropic_messages`, `open_ai_responses`, and
`open_ai_chat_completions`. Claude uses Messages, Codex uses Responses, and
OpenCode supports each format through its corresponding adapter. A gateway can
expose several formats under one provider and API credential. Subscription and
Zen providers use their fixed destinations. A provider's destination and protocols
become immutable once an account or typed credential references it, including
retired credentials. Create another provider to change destinations; labels,
models, and enabled state remain editable.

The Accounts form can create a provider and its typed AI credential inline.
Authentication type and compatible harnesses follow the selected provider.
Inline credential creation inherits the account's ownership and profile scope.

A Gemini API provider binds its key to the Antigravity harness. See [Antigravity](ANTIGRAVITY.md).

## Generic ACP Harness Adapter (`HarnessKind::Acp`)

Gatehouse supports arbitrary Agent Client Protocol (ACP v1) CLI agents through the `mochiba-orch-acp` driver (`harness = "acp"`). Unlike built-in harnesses that bind to a fixed vendor CLI, ACP agents are registered locally on each orchestrator and selected by allowlisted slug.

### Orchestrator Configuration (`[acp.agents.<id>]`)

Clients and profiles never pass executable paths or CLI arguments over the HTTP API. Operators declare callable ACP agents in `orchestrator.toml` under `[acp.agents.<id>]` (up to `32` agents per orchestrator, IDs matching `[a-z0-9][a-z0-9_-]*` up to `64` bytes):

```toml
[acp.agents.cursor]
enabled = true
label = "Cursor Agent"
executable = "/usr/local/bin/cursor-agent"
args = ["acp"]
startup_timeout_ms = 45000
# image = "registry.example/cursor-agent@sha256:..." # required for container/k8s/OCI VM backends
```

- Orchestrator heartbeats advertise only `{id, label}` (`AcpAgentDescriptor`) for enabled agents, never host paths, static arguments, or secrets.
- Container, Kubernetes, Libvirt OCI, and Firecracker OCI backends require digest-pinned `image` values on enabled ACP agents.

### Profile Allowlisting, Launch, and Conversation Switching

- Profiles enable Generic ACP by including `HarnessKind::Acp` in `harnesses` and listing permitted slugs in `acp_agent_ids` (non-empty required whenever `HarnessKind::Acp` is enabled).
- `StartSessionRequest` enforces `harness == HarnessKind::Acp` if and only if `options.acp_agent_id` is `Some(id)` and `profile.acp_agent_ids` contains `id`. Orchestrator selection requires an enrolled healthy machine advertising that `acp_agent_id`.
- Generic ACP sessions use profile/Vault environment credentials or runtime credentials rather than Anthropic/OpenAI/Gemini provider accounts; native subscription auth files (`HARNESS_AUTH_FILE`) are rejected.
- Conversation switching supports `AgentTarget { harness: HarnessKind::Acp, acp_agent_id: Some(id), account_id: None, model }`, verifying both profile allowlisting and machine advertisement before switching.
- In the WebUI Composer and Agent Switch dialog, allowlisted ACP agents appear alongside built-in harnesses as `<Label> (ACP)` (falling back to `<id> (ACP)` when no orchestrator advertising that agent is online).

### ACP v1 Stdio Lifecycle and Guardrails

- `AcpDriver` spawns the registered executable directly (no shell) in an isolated session home, runs bounded `initialize` (`protocolVersion: 1`) and `session/new` (or `session/resume` / `session/load`) handshakes, and injects controlled `mcpServers` (`mochiba` bridge and profile-allowlisted external MCP servers) over private stdin JSON-RPC.
- Streaming session updates map to normalized `TextDelta`, `ReasoningDelta`, `ToolStarted`, `ToolCompleted`, `PlanProposed`, `ApprovalRequested`, `UsageObserved` (`UsageSource::Acp`, folded into `orch-usage` totals), and `TurnCompleted` events.
- Interactive permissions support `AllowOnce`, `AllowSession` (`allow_always` with `allow_once` fallback), and `Deny` (`reject_once`), rejecting `ApprovalPolicy::Auto`, requiring `FullAccess` to be explicitly granted in `allowed_approval_policies`, capping pending permission prompts at `32`, and cancelling pending prompts on `Interrupt` (`session/cancel`).
- `Terminate` stops the child cleanly via `ensure_process_terminated` (SIGTERM, grace window, then SIGKILL).
