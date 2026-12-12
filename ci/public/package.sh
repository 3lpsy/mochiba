#!/bin/sh
# Packs the gatehouse binary and the UI bundle (after build.sh and ui-build.sh) into
# target/public/gatehouse-v<version>-<arch>-linux.tar.gz.
set -eu
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-target}
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' || { echo 'invalid workspace version' >&2; exit 2; }
[ "$(uname -s)" = Linux ] || { echo 'the package is built on Linux' >&2; exit 2; }
[ -f dist/index.html ] || { echo 'dist/ has no UI bundle; run ui-build.sh first' >&2; exit 2; }
name=gatehouse-v$version-$(uname -m)-linux
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/$name" target/public
cp "$target/release/gatehouse" README.md "$stage/$name/"
cp -R dist "$stage/$name/public"
tar -C "$stage" -czf "target/public/$name.tar.gz" "$name"
