#!/bin/sh
set -eu
version=$(awk '/^name = "wasm-bindgen"$/ { found=1; next } found && /^version = / { gsub(/"/, "", $3); print $3; exit }' Cargo.lock)
[ "$(wasm-bindgen --version)" = "wasm-bindgen $version" ] || { echo "wasm-bindgen $version is required" >&2; exit 2; }
cargo build --locked -p mochiba-webui-app --profile wasm-release --target wasm32-unknown-unknown
mkdir -p dist/assets/fonts
wasm-bindgen --target web --no-typescript --out-dir dist --out-name webui "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm-release/gatehouse-webui.wasm"
cp webui/app/index.html webui/app/assets/app.css webui/app/assets/favicon.svg webui/app/assets/favicon.ico dist/
cp webui/app/assets/fonts/* dist/assets/fonts/
npm_config_registry=https://registry.npmjs.org/ sh webui/provider-rum/fetch-rum-sdk.sh webui/provider-rum/rum-sdk.toml dist/assets/vendor
