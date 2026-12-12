# mochiba-orch-network

Session-scoped egress through a trusted proxy and gateway. It does not isolate host packets;
blocking direct routes and alternate DNS is a separate runtime requirement. `mochiba-orch-core`
uses it for session proxies and `mochiba-networking` uses `PolicyEvaluator`.

- `PolicyEvaluator` evaluates host, resolved IPs, port, and protocol against a
  `gatehouse_wire::NetworkPolicy` across all three modes (`default_deny`, `default_allow`,
  `prompt`), returning `PolicyDecision` (`Allow`, `Deny`, `Prompt`). Deny rules always win,
  private/special-use IPs are blocked across all modes unless explicitly IP-allowed, and every
  resolved address must pass.
- `PolicyProxyLease` serves an authenticated HTTP/HTTPS streaming proxy (plain HTTP, TLS
  passthrough with strict ClientHello SNI checks, and optional TLS interception with an ephemeral
  session CA) with per-session credentials and connection limits.
- `NetworkPromptBroker` and `NetworkPromptHandle` coordinate interactive `Prompt`-mode decisions
  (`AllowOnce`, `AllowSession`, `Deny`, timeout, disconnect cleanup) with pre-publish fail-closed
  readiness gating and reserved event channel slots.
- `PolicyProxyBackend` wraps Local, Docker, or Podman backends to inject redacted proxy credentials
  and CA bundle variables, stripping proxy-provided capabilities before delegating to the inner
  backend. It adds no host packet isolation.
- `ServiceGateway`, `ProxyLease`, and `ProxyBackend` hold fixed-grant HTTP/TCP gateway primitives
  reserved for future service-tunnel wiring.
