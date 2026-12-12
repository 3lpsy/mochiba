# mochiba-trace-context

Names the units of work worth a span and carries their trace context across asynchronous work
and across the server/orchestrator boundary. It installs no provider, exporter, worker or network
client: until `mochiba-telemetry` does, every span here is a no-op and only the `tracing` side
remains.

- `Operation`: the fixed vocabulary (`session.create`, `oidc.token`, `kubernetes.request`, ...).
  A span's name is always one of these, never text from a request, a prompt or a transcript.
- `operation(name, future)` and `operation_result(name, future)`: one span around a unit. The
  second marks the span failed when the unit returns `Err`. A unit dropped before it ends is
  marked cancelled.
- `Unit::new(name).with_session(..).with_action(..).with_model(..).with_job(..).with_items(..)`:
  the same with the attributes a span may carry. Values are checked: an id, a fixed name or a
  count, never free text. `run_reported(future, reason)` closes a failed unit with
  `reason(&error)` alone, for errors whose text can hold paths or a peer's words.
- An outbound unit (`Operation::destination`: `openid`, `speech`, `webhook`, `push`, `forge`,
  `skills`, `secrets`, `registry`, `deployer`, `kubernetes`, `agent`, `mcp`, `gateway`) is a
  client span that names its destination's kind, never its host. Inside it `note_status`, `note_resends`,
  `note_peer`/`note_url`/`note_host` and `note_upstream_code` record what its one closing line
  says: `outbound call finished` at debug, or a warning when it failed, was answered outside
  2xx, was dropped or took longer than `set_slow_outbound_threshold`.
- `traceparent()` is the header that continues the trace elsewhere; `in_remote_context` runs
  work another process asked for under the `traceparent` it sent.
- `parent(headers)`: the validated W3C `traceparent` of a request, without baggage.
- `current_identity()`: the trace and span ids of the current context, for log lines.
- `database_query(system, elapsed)`: a `database.query` span inside a request or a unit, and a
  warning with no statement in it past `set_slow_query_threshold`. `count_statements` totals
  the statements of a scope; work that outlives its scope counts nowhere.
- `note_actor(id)`, `note_session(id)`: who asks and for which session, on the request's span.

Never pass a token, a body, a prompt, a transcript or a tool argument to anything here.
