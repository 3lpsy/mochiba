# Rust logging fixture

The feature-gated `rum-error-harness` binary exposes the real logging and browser
telemetry calls for browser tests. Bind its WASM output as `bridge.js` and
`bridge_bg.wasm` alongside this page. The normal application keeps its own entrypoint.
