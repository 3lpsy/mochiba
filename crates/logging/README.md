# mochiba-logging

Process logging shared by the Gatehouse and orchestrator entrypoints. The `gatehouse` binary calls
`init` with `Config::from_env("GATEHOUSE")?` and the command's console stream; `mochiba-orch-logging` does
the same with the `ORCH` prefix.

- `Config::from_env` reads `<PREFIX>_LOG` (then `RUST_LOG`, default `info`), `<PREFIX>_LOG_FILE`
  and `<PREFIX>_LOG_FORMAT` (`text` or `json`). It caps `sqlx`, `hyper`, `h2`, `reqwest` and
  `rustls` at `warn` unless the filter names them, and rejects an invalid filter.
- `init` installs console logging on `config.console` (stdout for services, stderr for one-shot
  commands whose stdout is data) and an optional append-only file. A new file is created mode
  0600; a symlink or non-regular file is refused. Call it once per process.
- `SlowThresholds::from_env(prefix)` reads `<PREFIX>_LOG_SLOW_{REQUEST,QUERY,OUTBOUND}_MS`;
  `apply()` sets the request log's, every database's and every outbound call's threshold.
- JSON output takes `trace_id`, `span_id` and `trace_flags` from the active
  `mochiba-trace-context` identity and drops caller fields with those names.

File output is synchronous and never rotates. `docs/LOGGING.md` covers the operator settings.
