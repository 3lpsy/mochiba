# Browser build fixtures

`fixtures/reconnect.png` is the image the Rust browser journeys attach. The provider protocol mocks
are the `gatehouse-mock-provider` binary in `crates/gatehouse/mock-provider/`. The `_ui-check-wbg`
recipe checks the installed wasm-bindgen CLI against `Cargo.lock`.

Run `just cargo-ui-e2e` to build the browser bundles and execute the real journeys.
