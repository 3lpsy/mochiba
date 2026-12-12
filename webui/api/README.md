# mochiba-webui-api

Typed same-origin requests from the web UI to the Gatehouse `/api/v1` API, with no native server
dependencies. The app, settings and terminal crates use it. It re-exports `mochiba-wire` as
`wire` and `mochiba-workspace` as `workspace`.

- `Client` holds the browser session's CSRF token. Its methods cover login and logout, sessions and
  their events, commands, files, terminals and usage, profiles, machines, credentials, teams,
  providers, workspaces, network policies, skills, tokens, preferences and agent switches.
- Requests route through `mochiba-apiclient::ApiClient` and its `Transport` trait (supplied in the
  browser by `mochiba-webui-provider-api`'s `WebTransport`). They stay under `/api/v1/`, send
  cookies same-origin only, refuse redirects, skip the cache and attach `X-CSRF-Token` to every
  write. Bodies are capped at 2 MiB, responses at 8 MiB.
- Failures map to the short user-facing messages of `ApiError`. A 401 on any call but logout runs
  the callback set with `set_on_unauthenticated`.
- The `sse` module provides typed SSE wire parsers (`SessionStreamItem`, `CatalogStreamItem`,
  `TerminalStreamItem`, `EgressStreamItem`), cursor URL builders, `StreamMode` / `StreamFallback`
  backoff state, and a bounded RAII browser `EventSourceStream` that closes on transport error and
  detaches listeners on drop.

Path segments are validated before a URL is built. Outside `wasm32`, the default transport returns
`ApiError::BrowserRequired`, while tests can inject any in-memory `Transport` with
`Client::with_transport`.
