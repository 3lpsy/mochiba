#!/bin/sh
# Fetch the pinned browser RUM SDK and write its bundle and licence into a build's output (RUM contract v1).
# The pin decides every byte: a source serving other bytes stops the build, and nothing replaces a missing file.
set -eu

[ "$#" -eq 2 ] || { echo "usage: fetch-rum-sdk.sh <rum-sdk.toml> <out dir>" >&2; exit 2; }
pin=$1
out=$2
[ -f "$pin" ] || { echo "error: no pin at $pin" >&2; exit 2; }

field() {
  awk -v key="$1" '
    index($0, key " = \"") == 1 && $0 ~ /"$/ { n++; v = substr($0, length(key) + 5); v = substr(v, 1, length(v) - 1) }
    END { if (n != 1) exit 1; print v }
  ' "$pin" || { echo "error: $pin must set $1 exactly once" >&2; exit 2; }
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

package=$(field package)
version=$(field version)
tarball_sha256=$(field tarball_sha256)
bundle_sha256=$(field bundle_sha256)
license_sha256=$(field license_sha256)
printf '%s\n' "$package" | grep -Eqx '@[a-z0-9-]+/[a-z0-9-]+' || { echo "error: malformed package in $pin" >&2; exit 2; }
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' || { echo "error: malformed version in $pin" >&2; exit 2; }
for hash in "$tarball_sha256" "$bundle_sha256" "$license_sha256"; do
  printf '%s\n' "$hash" | grep -Eqx '[0-9a-f]{64}' || { echo "error: malformed SHA-256 in $pin" >&2; exit 2; }
done

# Builds use the configured dependency proxy without a public fallback.
: "${npm_config_registry:?npm dependency proxy required}"
registry=$npm_config_registry
case $registry in
  https://*) ;;
  *) echo "error: the npm registry must be an https:// URL" >&2; exit 2 ;;
esac
printf '%s\n' "$registry" | grep -Eqx 'https://[A-Za-z0-9._~:/@%+-]+' || { echo "error: malformed npm registry URL" >&2; exit 2; }
case $registry in */) ;; *) registry="$registry/" ;; esac

cache=${RUM_SDK_CACHE:-target/rum-sdk}
tarball="$cache/$tarball_sha256.tgz"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

if [ -f "$tarball" ]; then
  if [ "$(sha256 "$tarball")" != "$tarball_sha256" ]; then
    rm -f "$tarball"
    echo "error: the cached $package $version tarball has other bytes than the pin; removed it" >&2
    exit 1
  fi
else
  url="${registry}${package}/-/${package#*/}-${version}.tgz"
  curl --proto '=https' --tlsv1.2 -fsSL --retry 2 -o "$work/sdk.tgz" "$url" \
    || { echo "error: could not fetch $package $version from $registry" >&2; exit 1; }
  if [ "$(sha256 "$work/sdk.tgz")" != "$tarball_sha256" ]; then
    echo "error: $registry served other bytes than the pin for $package $version" >&2
    exit 1
  fi
  mkdir -p "$cache"
  mv "$work/sdk.tgz" "$tarball.part.$$"
  mv "$tarball.part.$$" "$tarball"
fi

tar -xzf "$tarball" -C "$work" package/bundle/openobserve-rum.js package/LICENSE \
  || { echo "error: the $package $version tarball lacks its bundle or licence" >&2; exit 1; }
[ "$(sha256 "$work/package/bundle/openobserve-rum.js")" = "$bundle_sha256" ] \
  || { echo "error: the $package $version bundle has other bytes than the pin" >&2; exit 1; }
[ "$(sha256 "$work/package/LICENSE")" = "$license_sha256" ] \
  || { echo "error: the $package $version licence has other bytes than the pin" >&2; exit 1; }

mkdir -p "$out"
cp "$work/package/bundle/openobserve-rum.js" "$out/openobserve-rum.js"
cp "$work/package/LICENSE" "$out/openobserve-rum-LICENSE"
echo "rum-sdk: $package $version in $out"
