# mochiba-orch-codex

The Codex driver. `CodexDriver` runs `codex app-server --listen stdio://` and speaks JSON-RPC
through `mochiba-orch-codex-wire` and `mochiba-orch-jsonl` (1 MiB lines). `mochiba-orch` registers it.

- `probe` accepts only Codex `0.146.1`, and launch holds the version in the `initialize` answer's
  user agent (`<originator>/<version>`) to the same range.
- Startup sends `initialize`, lists models, then starts or resumes a thread. Approval policies
  map to `untrusted`, `on-request` or `never`, and the sandbox to `workspace-write`, or
  `danger-full-access` under full access. Auto is refused.
- A provider endpoint becomes a `gatehouse` model provider set through `-c` overrides, and its
  model list replaces the discovered one.
- The session maps notifications to `HarnessEvent`s and answers approval, permission, tool input
  and MCP elicitation requests. Steering and resize are unsupported.
- Stderr never leaves the driver. A failed startup logs only a fixed category, such as
  `codex_home_missing`, with the exit status and byte count.
