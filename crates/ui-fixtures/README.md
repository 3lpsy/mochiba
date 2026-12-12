# mochiba-ui-fixtures

Typed API fixture generator for local Mochiba web UI previews and `forge-ci uishot` captures.

## Role

- Serializes real `mochiba-wire`, `mochiba-conversation`, `mochiba-goal`, `mochiba-workspace`,
  `mochiba-wire-workers`, and `mochiba-wire-workflows` DTOs into `uishot` schema v1 JSON bundles
  without starting a server, database, or orchestrator.
- Emits deterministic scenarios (`default`, `empty`, `signed-out`, `signed-out-oidc`,
  `signed-out-local`, `signed-out-none`, `signed-out-config-error`, `reauth`, `member`,
  `imported-theme`, `error`, `auth-error`, `light`, `running`, `approval`, `approval-error`,
  `session-rich`, `session-multimedia`, `session-virtualized`, `session-starting`,
  `session-failed`, `session-ending`, `session-switching`, `setup-attention`, `credentials-only`,
  `files`, `files-readonly`, `files-error`, `files-edge`, `usage-edge`, `usage-empty`,
  `agent-tools`) covering web-renderable auth, workbench, panel, modal, settings, workflow, and
  SSE mock stream states.

## Usage

```text
cargo run -p mochiba-ui-fixtures -- --list
cargo run -p mochiba-ui-fixtures -- --scenario default
cargo run -p mochiba-ui-fixtures -- --all
```
