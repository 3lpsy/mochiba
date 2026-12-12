# gatehouse

The one `gatehouse` executable. `main.rs` parses `gatehouse_cli::Cli`, installs logging (`ORCH`
prefix for orchestrator commands, `GATEHOUSE` otherwise, none for `api`), starts trace export for
`server`, `orchestrator daemon` and `orchestrator dev-worker`, then dispatches:

- `server run` reads secrets and TLS files of at most 64 KiB and calls `gatehouse_server::serve`.
- `server dev` (`src/dev/`) runs a single-host stack in its data directory: SQLite, vault, identity
  authority, a self-signed certificate, an administrator from `GATEHOUSE_DEV_USERNAME` and
  `GATEHOUSE_DEV_PASSWORD`, and an embedded mTLS worker or an export for `dev-worker`. It refuses
  an existing server's users and a renamed, disabled or demoted development administrator.
- Other orchestrator commands go to `gatehouse_orch::run_standalone`, `api` to `gatehouse_api::run`.

`mock-provider/` builds `gatehouse-mock-provider`, the credential-free `agy`, `claude`, `codex` and
`opencode` the tests run. `tests/` holds CLI, daemon, dev startup and browser and RUM journeys.
