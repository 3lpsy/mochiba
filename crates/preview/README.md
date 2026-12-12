# mochiba-preview

Authenticated browser preview access checks, lease lifecycle, and bounded tunnel stream bridging for Gatehouse.

## Responsibilities

- Authorizes session preview requests against owner, active session status, profile/session grants, pinned network policy revisions, workspace runtime access, and worker `ServiceTunnels` capability.
- Manages short-lived, separate-origin preview leases and enforces `mochiba-tunnel` relay grants and instant revocation.
- Bridges HTTP/WebSocket preview streams over the orchestrator control channel with continuous lease re-validation.
