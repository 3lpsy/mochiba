#!/bin/sh
set -eu
# gatehouse-compose-check runs the Compose helper under ci/internal/, which the public mirror leaves out.
[ -d "$(dirname "$0")/../internal/docker/compose" ] || set -- --exclude mochiba-compose-check "$@"
exec cargo test --workspace --locked --no-fail-fast "$@"
