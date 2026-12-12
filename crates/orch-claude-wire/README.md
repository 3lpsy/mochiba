# mochiba-orch-claude-wire

Typed, bounded contracts for Claude Code's stream-json protocol. `mochiba-orch-claude` is its only user.

- `ClaudeOutput::decode` parses one stdout line within a byte limit into `Init`, `System`,
  `Assistant`, `User`, `StreamEvent`, `Result` or `ControlRequest`. Any other type becomes
  `Unknown` and keeps its raw JSON.
- `ClaudeInput` builds stdin lines: text and image messages, `initialize`, model, effort and
  permission-mode changes, interrupts, permission allow and deny, dialog cancel and control
  rejection. `encode` enforces the line limit.
- Identifiers, kinds and text have size caps and reject NUL. Session and turn IDs must be UUIDs
  (`ensure_session_id`).
