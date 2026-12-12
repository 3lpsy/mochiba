# mochiba-webui-provider-api

Dioxus API context provider and browser transport for the Mochiba web UI.

## Role

- Wraps `mochiba-apiclient::HttpTransport::same_origin()` in `WebTransport` on `wasm32` (with a
  host stub so workspace clippy and host tests compile without a browser).
- Reports failed HTTP, transport, and decode calls through `mochiba-webui-logging` so RUM captures
  structured `server`, `transport`, and `decode` error fields while skipping expected 401 and 403
  auth transitions.
- Provides `ApiProvider` and `use_api()` to supply `WebApiClient` and `mochiba-webui-api::Client`
  instances backed by `WebTransport`.

## Callers

- `mochiba-webui-app` mounts `ApiProvider` above the auth shell and workbench, and reads `use_api()`
  to create unauthenticated and CSRF-scoped browser clients.
