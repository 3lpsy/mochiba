# Service logs

Gatehouse and the orchestrator use tracing. Servers, the daemon and the development
worker log to stdout. One-shot commands (`orchestrator run`, `probe`, `config`,
`capabilities`, `enroll`, `new-id`) log to stderr, so their stdout carries only their
output, such as `run`'s JSONL events. Optional files append the same events without ANSI escapes. Existing files are preserved.
New files are private, and symlinks or non-regular files are rejected. File output
is synchronous; configure external rotation and retention for long-running servers.

| Process | Filter | Optional file |
| --- | --- | --- |
| Gatehouse server / `dev` | `GATEHOUSE_LOG` | `GATEHOUSE_LOG_FILE` |
| Orchestrator / `dev-worker` | `ORCH_LOG` | `ORCH_LOG_FILE` |

Filters accept tracing directives such as `debug,orch_control=trace`. A nonempty
service filter takes precedence over `RUST_LOG`; the default is `info`. Invalid
filters fail startup. SQL and HTTP/TLS dependency diagnostics default to warnings,
unless explicitly overridden. Enabling dependency traces may expose application
data and should be avoided with real credentials.

Compose forwards the service variables. File paths refer to the container;
`/data/gatehouse.log` and `/data/orchestrator.log` use the respective development
state volumes, which Compose teardown removes. Blank paths disable file output. Recreate services after changing
these environment settings.

HTTP events include method, matched route template, status, and duration. Rejections
include reasons such as `origin_mismatch`, `missing_csrf_token`, `csrf_mismatch`, `invalid_credentials`,
`token_expired`, and `token_revoked`. Origin failures name the configured origin.
Request bodies, raw URL queries, credentials, cookies, prompts, and terminal data
are excluded. Each response has one completion event. Successes and routine 401/404/409/410
responses are debug events, as are missing, expired, and revoked token details.
Other client failures are warnings; server failures are errors. Login, origin,
and CSRF rejection reasons remain warnings. Use
`GATEHOUSE_LOG=info,gatehouse_server::http::logging=debug,gatehouse_server::auth::tokens=debug`
to inspect polling responses and token rejection reasons. Login success and service/control lifecycle events are
info events. Connection loss logs before retrying, and filesystem/terminal/session
failures identify the request or session without logging its contents.

Logs remain server-side; client errors intentionally stay generic. There is no
browser log viewer or in-memory log history yet. Production should collect stdout
or manage the optional files through its logging system.

## Optional trace export

Only server, development server, daemon and development worker commands initialize
telemetry. API calls, enrollment, probes, configuration checks and one-shot harness
runs do not initialize an exporter. Tracing is disabled by default.

| Setting suffix | Gatehouse prefix | Orchestrator prefix | Default |
| --- | --- | --- | --- |
| `TRACING_ENABLED` | `GATEHOUSE_` | `ORCH_` | `false` |
| `TRACING_ENDPOINT` | `GATEHOUSE_` | `ORCH_` | empty |
| `TRACING_HEADERS_FILE` | `GATEHOUSE_` | `ORCH_` | absent |
| `TRACING_CA_FILE` | `GATEHOUSE_` | `ORCH_` | absent |
| `TRACING_SAMPLE_RATE` | `GATEHOUSE_` | `ORCH_` | `0.1` |
| `TRACING_SERVICE_NAME` | `GATEHOUSE_` | `ORCH_` | `gatehouse` / `gatehouse-orchestrator` |
| `TRACING_ENVIRONMENT` | `GATEHOUSE_` | `ORCH_` | `production` |
| `LOG_FORMAT` | `GATEHOUSE_` | `ORCH_` | `text`, optional `json` |
| `LOG_SLOW_REQUEST_MS` | `GATEHOUSE_` | `ORCH_` | `1000` |
| `LOG_SLOW_QUERY_MS` | `GATEHOUSE_` | `ORCH_` | `200` |
| `LOG_SLOW_OUTBOUND_MS` | `GATEHOUSE_` | `ORCH_` | `30000` |

The three `LOG_SLOW_*_MS` thresholds (0 to 600000, 0 never warns) apply with tracing on or
off: a request slower than its threshold logs `slow request` with its route, status and
database statement count; a statement logs `slow query` without its SQL; a call to another
service logs `slow outbound call` with its destination kind and host.

The endpoint is the full credential-free HTTPS OTLP trace URL. Redirects and
ambient proxies are disabled. Export headers come from a private regular JSON file
of at most 8192 bytes with at most 16 unique headers. Projected secret-volume links
are supported. Disabled tracing does not open that file or start an export worker.

An optional public CA file adds trust for a private collector without replacing
built-in WebPKI roots or hostname verification. It must be a regular PEM file of
at most 65536 bytes containing 1 to 16 certificates and whitespace only, with no keys
or other PEM blocks. Projected links are supported. Invalid configured input fails
tracing initialization; disabled tracing does not read the file.

What is exported is a closed list (`mochiba-trace-context`'s `Operation`):

- One `http.request.handle` server span per HTTP request, with method, route template and
  status, on the main, editor and preview listeners. A valid `traceparent` is continued
  only from a loopback peer (the TLS front); any other caller starts its own trace.
  `/health` and `/ready` take none. An event stream ends its span with the response head,
  so a tab left open is not an hours-long span; an upgraded WebSocket answers with an
  empty body and ends there too. Unary gRPC calls from orchestrators take the same span with the method path as the route; the
  long-lived `Connect` and `EgressTunnel` streams take none.
- Domain units: `session.create`, `session.dispatch` (with the command's action, such as
  `respond_approval`), `session.end`, `session.end_confirm` (the runtime cleanup confirmed
  after the request), `session.revoke`, `session.report` (assignment and filesystem results,
  turn checkpoints), `conversation.switch` and `conversation.rollback` on the server;
  `session.start`, `session.command`, `session.filesystem` (with the operation kind, such as
  `read` or `write`), `session.cleanup`, `container.create` and `container.cleanup` on the
  orchestrator. The server sends the orchestrator its `traceparent` with each start, command
  and filesystem request, so both halves are one trace.
- Background units: `workflow.advance`, `workflow.cleanup`, `delegation.advance`,
  `goal.advance`, `followup.dispatch`, `notification.deliver`, `push.deliver`,
  `worker.reconcile`, `worker.orphans`, `worker.sweep` (job `vault_leases`,
  `agent_tool_tokens`, `attachments`, `read_chunks` or `workflow_webhooks`),
  `worker.backup` (job `database_copy`),
  `startup.migrations` and `startup.seed`.
- Outbound client spans that name only the kind of destination: `oidc.*` (`openid`),
  `speech.*`, `webhook.send`, `push.send`, `forge.call`, `git.command` (`forge`, a `git`
  run with credentials, named by its stage, with `process.exit.code`), `secret.fetch`
  (`secrets`, named by provider, with `process.exit.code`),
  `skill.fetch`, `registry.fetch`, `deployer.*`, `kubernetes.request`, `agent.request`,
  `mcp.request`, `mcp.token_refresh`, `control.connect` and `gateway.call`.
- `database.query` spans with timing and `db.system.name` only, under a request or a unit.

Attributes are an allow-list: method, route, status, `error.type`, `db.system.name`, the
actor and session ids, the job, the action, the model name, the destination kind, resend,
item and statement counts, and a subprocess's exit code. Events and links are dropped. No agent message, prompt,
transcript, tool argument, command argument, environment value, SQL, credential or URL
enters a span. Queues hold at most 256 spans, batches at most 32, requests time out after
two seconds, and exporter shutdown waits at most five seconds. A collector that stops
taking batches is one `Telemetry export failed` warning at the 1st, 2nd, 4th... failed
batch, with its host and the reason, and one `Telemetry export recovered` line when it
takes one again. JSON logs use trace and span IDs from the active OpenTelemetry context;
caller fields cannot replace them. Each unit also logs one closing line with `op`, its
elapsed time and, for an outbound call, destination, host, status and attempts. An answer
outside 2xx is a warning, except the ones an operation expects (a Kubernetes 404 or 409);
the span fails only when the caller does. A failed
unit's line carries the error's text only where that text is fixed; orchestrator session and
runtime units say a fixed reason instead, since a harness or backend message can hold paths.

## Optional browser RUM

`GATEHOUSE_RUM_ENABLED=true` enables runtime configuration for signed-in browser
sessions. Set `GATEHOUSE_RUM_ORGANIZATION` and `GATEHOUSE_RUM_CLIENT_TOKEN` to a
RUM-only organization identifier and public browser ingestion token. These values
are visible to authenticated users and must never contain server credentials.
`GATEHOUSE_RUM_SITE` is an optional HTTPS collector host and port without a scheme
or path; empty uses a same-origin relay supplied by the deployment.

`GATEHOUSE_RUM_SERVICE`, `GATEHOUSE_RUM_ENVIRONMENT`, and
`GATEHOUSE_RUM_SESSION_SAMPLE_RATE` default to `gatehouse-webui`, `production`,
and `100`. The last value is an integer percentage. Backend trace propagation is
limited to same-origin HTTPS API requests when `GATEHOUSE_TRACING_ENABLED` is also
true. SDK 0.4.3 is hash-pinned and served as a local asset. Replay is always zero.

The browser auth owner controls configuration and opaque account UUID adoption.
Login/logout/401 and cancelled or superseded attempts clear collection consent.
When enabled, RUM sends what identifies a bug: the real error and panic message, HTTP
status and method, the URL with its query, the route template, the server's error body
(every failed answer except 401 and 403), the error kind, source file and line, and ids.
Credentials, auth session tokens and GPS coordinates are the only things redacted, by
`rum_redact` in `webui/provider-rum/src/rum.js`. Inputs stay masked and SDK console
copies are dropped.

HTTP serving owns HTTP/1, HTTP/2 protocol children, streaming bodies and editor
upgrade relays. Shutdown first drains connections, then cancels and awaits their
scopes before closing telemetry. A disposal deadline returns an error and logs
an unfinished-scope count. The standalone daemon routes SIGINT and SIGTERM through
its control-loop cleanup and exporter drain.

The justfile and Compose wrapper compile the checkout HEAD into server and browser
metadata; Compose passes it as a build argument because its staged context excludes
Git metadata. forge-ci builds are commit-free and embed no revision: their records
and release pages name the commit.
This adds no deployment setting or credential. Local uncommitted edits still
require separate source provenance; a checkout revision alone does not attest them.
