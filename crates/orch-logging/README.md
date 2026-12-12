# mochiba-orch-logging

Logging setup for the orchestrator role. `init(console)` calls `gatehouse_logging::init` with the
`ORCH` prefix and the console stream the caller picks. `ORCH_LOG` sets the filter (falling back to `RUST_LOG`, then `info`), `ORCH_LOG_FILE`
selects a log file and `ORCH_LOG_FORMAT` picks `text` or `json`. The `gatehouse` binary calls it
for `gatehouse orchestrator` only.
