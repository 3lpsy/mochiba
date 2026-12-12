# mochiba-tunnel

Purpose-bound stream grants and a bounded duplex byte relay. No workspace crate depends on it yet.

- `RelayAuthority` holds installed `RelayGrant`s. Only the controller actor it was created with may
  `install` or `revoke` a grant. Reinstalling a grant ID succeeds only with identical content.
- A grant binds a `RelayScope` (actor, profile, workspace, placement, orchestrator, connection,
  route revision, egress side and a `RelayPurpose`) to an expiry of at most one hour and
  `RelayLimits` on bytes, idle and write timeouts and connections.
- `acquire` returns a `RelayPermit` only when the expected scope matches exactly and the grant is
  live, unrevoked and under its connection limits. `RelayPermit::relay` copies both directions in
  32 KiB buffers and stops on expiry, revocation, idle timeout or the combined byte limit.

Callers own identity and destination policy. Build the expected `RelayScope` from the
authenticated peer and current authorized assignment, never from client assertions.
