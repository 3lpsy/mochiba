# mochiba-orch-core

`SessionManager` runs the orchestrator's sessions. It authorizes each assignment against an
`OrchestratorPolicy`, prepares the workspace and private home, launches through a driver and a
backend, and numbers the events. `mochiba-orch-control` drives it and `mochiba-orch` builds it.

- `PolicyBuilder` defaults are narrow (local backend, `untrusted` and `on_request`, allow once or
  deny). The composition root widens them explicitly.
- Every call names an actor, and ownership and the session's granted actions are checked each
  time. Start, command and terminal requests replay by key and fail if the payload changed.
- `start_with_services` binds credential leases, a local proxy grant and a Git workspace to one
  assignment.
- Sessions add filesystem and Git views, PTY terminals, a code-server editor and a usage journal
  (`.control/usage.json` under the session home root). Terminals, the editor and suspension
  require local execution.
