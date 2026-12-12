# mochiba-orch-opencode

The OpenCode driver. `OpenCodeDriver` runs `opencode serve` and talks to it over HTTP and
server-sent events through `mochiba-orch-opencode-wire`. `mochiba-orch` registers it.

- Each launch generates a random Basic credential, passed only as `OPENCODE_SERVER_PASSWORD`. On the
  local backend OpenCode binds 127.0.0.1 port 0 and the driver reads the bound port from its
  `opencode server listening on` stdout line, so no other process can take the port first;
  containers listen on `container_port`, which the backend publishes to host loopback. The client accepts only a loopback endpoint and follows no
  proxy or redirect.
- Readiness waits for `/global/health` and an OpenAPI document that lists every route the driver
  calls. Any semantic version is accepted.
- Approval policies map to OpenCode's `permission` setting (`ask`, `deny`, `allow`); Auto is
  refused. Models from a provider endpoint replace OpenCode's own model fetch.
- The provider session must belong to the workspace directory, on resume too. The event stream
  reconnects up to `max_sse_reconnects` times, then the session fails.
