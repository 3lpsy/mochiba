# mochiba-orch-claude

The Claude Code driver. `ClaudeDriver` implements `orch_driver::HarnessDriver` by running
`claude --print` in stream-json mode over stdio. `mochiba-orch` registers it.

- Launch turns off setting sources and MCP servers (`--setting-sources=`, an empty
  `--strict-mcp-config`), routes permission prompts to stdio and maps the approval policy to
  `--permission-mode`. `--allow-dangerously-skip-permissions` is added only when full access is
  the policy or one of the allowed policies.
- `probe` and the `system/init` message both require Claude Code `>=2.1.205, <3.0.0`.
- The session frames stdout with `mochiba-orch-jsonl` (`max_line_bytes`, 1 MiB by default), decodes it with
  `mochiba-orch-claude-wire` and emits `HarnessEvent`s: deltas, tool approvals, turn results, token usage
  and subscription rate-limit windows. Stderr is read and discarded.
- Native dialogs are cancelled and unknown control requests rejected. User-input replies and
  resize are unsupported; suspend and resume signal the process.
