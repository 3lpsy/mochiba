# mochiba-apiclient

Dual-target HTTP API client for Gatehouse `/api/v1` routes.

## Role

- Defines `ApiRequest`, `ApiResponse`, `Method`, `ApiClientError`, `ApiFailure`, and the `Transport`
  trait (`send` and `report`).
- Provides `HttpTransport` backed by `gloo-net` (`fetch` with same-origin credentials, no redirects,
  `no-store` cache, `X-CSRF-Token`, and an 8 MiB streaming body cap) on `wasm32`, and `reqwest` on
  native targets.
- Provides `ApiClient<T: Transport>` to validate requests, decode JSON responses, map status codes,
  and report failures through `Transport::report`.

## Callers

- `mochiba-webui-provider-api` wraps `HttpTransport::same_origin()` in `WebTransport` with browser
  logging and RUM error reporting.
- `mochiba-webui-api` routes every browser endpoint method through `ApiClient` and `Transport`.
