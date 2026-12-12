# mochiba-telemetry

Optional export of traces to an OTLP/HTTP collector, in the shape the sibling projects use.
With `<PREFIX>_TRACING_ENABLED` unset or `false` (the default) nothing here runs: no provider,
no thread, no client, and neither the header file nor the CA file is opened.

- `TracingSettings::from_env(prefix, service)`: `GATEHOUSE_TRACING_*` for the server,
  `ORCH_TRACING_*` for orchestrators (enabled, endpoint, headers file, CA file, sample rate,
  service name, environment). `describe()` is the startup line; it names no endpoint or header.
- `TracingRuntime::new(settings, version, revision)`: validates the settings, reads the private
  header file, starts the exporter thread and installs the global provider. `shutdown()`
  flushes within five seconds; dropping it does the same.
- `trace_request`: the axum middleware. One `http.request.handle` server span per request,
  continued from a valid `traceparent`, answered with the span's own; an event stream or an
  upgrade ends it with the response head. `trace_rpc` gives a unary gRPC call the same span.
  Both take the tracing switch as an argument.
- `processor`: a queue of 256 spans sent in batches of 32. A full queue drops spans and counts
  them; it never blocks a request.
- `transport`: HTTPS only, protobuf, no redirects, no proxy, two-second timeouts, an optional
  public CA bundle for a private collector.
- `outage`: a collector that stops taking batches is one `Telemetry export failed` warning at
  the 1st, 2nd, 4th... failed batch, with the collector's host and the reason, and one
  `Telemetry export recovered` line when it takes one again.
- `policy`: the allow-list. A span leaves only if its scope is `gatehouse.explicit`, its name
  is `http.request.handle`, `database.query` or an `Operation`'s, and every attribute is one of:
  method, route template, status, `error.type`, `db.system.name`, the actor id, the session id,
  the job, the command action, the model name, the destination kind and the resend, item and
  statement counts. Events and links are dropped.

`docs/LOGGING.md` lists every setting and what each span carries.
