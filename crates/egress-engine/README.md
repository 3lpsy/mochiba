# mochiba-egress-engine

Transport-agnostic egress policy compiler, dual-placement L4/L7 credential-injection proxy,
filtered Git SSH agent signer, leak containment scrubber, and stateless Tier 2 tunnel forwarder.

- **Policy & Simulation**: `CompiledEgressPolicy`, `compile_policy`, `simulate_policy`, and
  curated `EgressPreset` / `preset_rules` compile ordered `EgressRule`s with global deny-before-allow
  and canonical path normalization.
- **Dual-Placement Engine**: `EgressEngine` runs either in a trusted Tier 1 host orchestrator or
  in-process inside Gatehouse (Tier 2), terminating TLS with `SessionCaBundle`, resolving secrets
  through `SecretResolver`, prompting via `PromptDecider`, and streaming events to `EgressEventSink`.
- **Stateless Tunneling**: `TunnelFrame` / `serve_egress_tunnel` / `EgressTunnelForwarder` multiplex
  HTTP CONNECT, plain HTTP, SOCKS5, filtered SSH-agent, and SSH TCP tunnel streams without holding
  Vault secrets or CA private keys on untrusted JIT workers.
