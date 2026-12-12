# mochiba-orch-testkit

Deterministic runtime and driver doubles for orchestrator tests. No real process starts.

- `ScriptedBackend` enforces configurable `RuntimeCapability` sets fail-closed, plays or
  deterministically replays `ProcessScript` items (stdout/stderr chunks, endpoints, signal-driven
  cancellation, exit status, and injected failures), and records specs, stdin writes and signals.
- `StubDriver` and `StubSession` check required backend capabilities on launch, record launches
  and commands, and emit deterministic events, usage observations, or errors.
- A dev-dependency only, of `mochiba-orch-core`, `mochiba-orch-control`, the drivers,
  `mochiba-orch-network` and `mochiba-server`.
