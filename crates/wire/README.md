# mochiba-wire

Transport-safe Gatehouse contracts and their structural validation, shared by the server, every
orchestrator crate and the web UI. It has no I/O and builds for the web UI's WASM target.

- `ActorId`, `CommandId`, `ProfileId`, `RequestId`, `SessionId` and `TurnId` wrap UUIDv7 values.
- `EnsureValid` checks an untrusted aggregate and returns every `Violation` (field, stable code,
  message) in one `ValidationErrors`.
- Session, harness, filesystem, terminal, editor, image, asset, skill, usage, network, runtime,
  workspace Git, credential lease and preference contracts. `ExecutionTarget` images must be
  digest-pinned.

Validation is structural; the server and orchestrator authorize. Leases carry public references
only. `GitCredentialValue` holds secrets and is serialized only inside the encrypted vault value.
`WorkspaceBinding` and `WorkspaceGitArtifact` come from the controller, never a browser request.
