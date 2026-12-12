# mochiba-orch-acp

Generic Agent Client Protocol (ACP v1) stdio harness driver for Mochiba orchestrators.

Executes operator-registered `[acp.agents.<id>]` CLIs behind the `HarnessDriver` and
`HarnessSession` contracts, normalizing streaming updates, tool calls, permission
requests, usage observations (`UsageSource::Acp`), plan mode, model selection, and
controlled `mcpServers` injection.
