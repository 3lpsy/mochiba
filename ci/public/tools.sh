#!/bin/sh
# Installs the toolchain rust-toolchain.toml names (with its WASM target) and the Cargo.lock
# wasm-bindgen CLI under PUBLIC_TOOLS (default ~/.local; binaries in its bin/).
set -eu
cd "$(dirname "$0")/../.."
root=${PUBLIC_TOOLS:-$HOME/.local}
if command -v rustup >/dev/null 2>&1; then rustup toolchain install; fi
version=$(awk '/^name = "wasm-bindgen"$/ { found=1; next } found && /^version = / { gsub(/"/, "", $3); print $3; exit }' Cargo.lock)
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' || { echo 'no wasm-bindgen version in Cargo.lock' >&2; exit 2; }
exec cargo install --locked --root "$root" wasm-bindgen-cli --version "$version"
