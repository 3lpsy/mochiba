# mochiba-orch-codex-wire

Bounded contracts for the Codex app-server JSON-RPC protocol. `mochiba-orch-codex` is its only user.

- Envelopes: `RpcId`, `RpcRequest`, `RpcNotification`, `RpcResponse`, `RpcError`, and
  `IncomingMessage::parse` for one received line.
- Parameters for `initialize`, `model/list`, thread start and resume, and turn start and
  interrupt, with Codex's approval policy, sandbox mode and sandbox policy types.
- `CodexNotification::parse` maps turn, item, message and reasoning delta, token usage and error
  notifications. Other methods stay `Unknown`.
- `ServerInteraction::parse` classifies server requests: command, file and permission approvals,
  tool user input and MCP elicitation. `approval_result`, `user_input_result` and
  `mcp_input_result` build the replies.
- `MAX_JSON_LINE_BYTES`, `MAX_OPAQUE_BYTES` and `MAX_TEXT_BYTES` are each 1 MiB.
