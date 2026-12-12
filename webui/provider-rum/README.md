# Browser RUM

The existing browser auth owner adopts RUM settings and an opaque account UUID from
`/api/v1/browser/me`. Failed, cancelled or superseded auth attempts cannot adopt a session.
Login, logout and 401 transitions deny collection before identity changes.

`src/rum.js` is the shared RUM contract v3, kept byte for byte with the sibling apps. It validates
the runtime settings and loads the pinned SDK from `/assets/vendor/openobserve-rum.js`. Every event
passes `rum_redact`, which removes credentials, auth session tokens and GPS coordinates and keeps
everything else: messages, URLs with their queries, server error bodies and ids. Errors are grouped
by route, method and status, or by callsite. Session replay is disabled and inputs are masked.

`report_error` takes a `ClientError`: its kind (`local`, `server`, `transport`, `panic`), target,
message, fields such as `http_status`, `http_method`, `url` and `server_error`, and callsite. The
logging crate reports every Rust ERROR event and panic through it.

`rum-sdk.toml` pins SDK 0.4.3 and its tarball, bundle and license hashes.
The UI build fetches through an explicit `npm_config_registry` dependency proxy.
The SDK is fetched during builds; deployment configuration stays out of generated bundles.

Run `node --test webui/provider-rum/tests/rum.test.mjs` for the loader and fetch contract.
