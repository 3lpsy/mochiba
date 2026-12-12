# Antigravity driver

Runs `agy acp` through an orchestrator execution backend. The driver owns one isolated process per session, negotiates ACP v1 and native Plan mode, streams output, and binds each tool approval and prompt response to the active turn. See [Antigravity setup](../../docs/ANTIGRAVITY.md).
