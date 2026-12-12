# mochiba-agent-tools-store

Low-level control-plane storage, policy intersection, cross-session grants, spawn lineage,
single-session token lifecycle, rate limiting, and metadata-only audit logs for Mochiba's
MCP agent tools.

This crate sits near the bottom of the workspace graph (depending only on `mochiba-state`,
`mochiba-accounts`, `gatehouse-wire`, and `gatehouse-store`) so session admission,
conversations, events, enrollment, workers, extractors, and the gateway can enforce live
agent-tool invariants without circular dependencies.
