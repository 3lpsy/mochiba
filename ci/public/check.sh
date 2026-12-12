#!/bin/sh
set -eu
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
exec sh ci/public/test.sh
