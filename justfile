# Mochiba task runner. The first segment of every name says what runs: cargo-* Cargo, fc-* forge-ci,
# fc-fj-* the Forgejo API, image-* the container engine, public-* only ci/public/, design-* the
# design/ renderers, docker-<prefix>-* that recipe in the toolchain image.
set positional-arguments

# The shared recipes .forgejo/ci.toml's [justfile] selects: `just fc-justfile-render`.
import? '.forgejo/forge-ci.just'

export RUSTUP_AUTO_INSTALL := "0"
export GATEHOUSE_SOURCE_REVISION := env("GATEHOUSE_SOURCE_REVISION", `git rev-parse --verify HEAD`)
web_crates := "-p mochiba-webui-app -p mochiba-webui-api -p mochiba-webui-appearance -p mochiba-webui-command-palette -p mochiba-webui-composer-voice -p mochiba-webui-followups -p mochiba-webui-logging -p mochiba-webui-model -p mochiba-webui-provider-api -p mochiba-webui-provider-rum -p mochiba-webui-page-settings -p mochiba-webui-view-terminal -p mochiba-webui-workflows -p mochiba-webui-component-icons -p mochiba-webui-component-ui -p mochiba-webui-component-panel-resize -p mochiba-webui-provider-workbench -p mochiba-webui-component-attachments -p mochiba-webui-component-workspace-picker -p mochiba-webui-component-usage -p mochiba-webui-component-requests -p mochiba-webui-component-composer-controls -p mochiba-webui-component-composer-mentions -p mochiba-webui-component-agent-switch -p mochiba-webui-component-session-tools -p mochiba-webui-component-composer -p mochiba-webui-component-transcript -p mochiba-webui-component-changes -p mochiba-webui-component-files -p mochiba-webui-component-workbench-chrome -p mochiba-webui-settings-core -p mochiba-webui-view-settings-account -p mochiba-webui-view-settings-agents -p mochiba-webui-view-settings-infra"

default:
    @just --list

[group('cargo')]
cargo-fmt:
    cargo fmt --all

[group('cargo')]
cargo-fmt-check:
    cargo fmt --all --check

[group('cargo')]
cargo-clippy *args:
    just _cargo clippy --locked --workspace --all-targets --keep-going "$@" -- -D warnings

# What forge-ci's crates gate runs.
[group('cargo')]
cargo-test *args:
    just _cargo nextest run --locked --workspace "$@"

[group('cargo')]
cargo-build *args:
    just _cargo build --locked --workspace "$@"

[group('cargo')]
cargo-build-release *args:
    just _cargo build --locked --release --workspace "$@"

# Run before pushing; `just cargo-ui-clippy` and `just cargo-ui-e2e` cover the web UI and browser journeys.
[group('cargo')]
cargo-check: cargo-fmt-check cargo-clippy cargo-test

# Moves [workspace.package] version by one part (major, minor or patch) and refreshes Cargo.lock.
_version-bump part:
    #!/usr/bin/env bash
    set -euo pipefail
    cur="$(sed -n '/^\[workspace\.package\]/,/^\[/p' Cargo.toml | sed -n 's/^version = "\([^"]*\)"/\1/p' | head -n1)"
    [[ "$cur" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || { echo "error: [workspace.package] version '$cur' is not X.Y.Z" >&2; exit 1; }
    major="${BASH_REMATCH[1]}"; minor="${BASH_REMATCH[2]}"; patch="${BASH_REMATCH[3]}"
    case '{{ part }}' in
      major) major=$((major + 1)); minor=0; patch=0 ;;
      minor) minor=$((minor + 1)); patch=0 ;;
      patch) patch=$((patch + 1)) ;;
      *) echo "error: unknown bump part '{{ part }}'" >&2; exit 1 ;;
    esac
    new="${major}.${minor}.${patch}"
    awk -v new="$new" '
      /^\[/ { inpkg = ($0 == "[workspace.package]") }
      inpkg && /^version[[:space:]]*=/ && !done { sub(/"[^"]*"/, "\"" new "\""); done = 1 }
      { print }
    ' Cargo.toml > Cargo.toml.tmp && mv Cargo.toml.tmp Cargo.toml
    cargo metadata --offline --format-version 1 > /dev/null
    echo "[workspace.package] version: ${cur} -> ${new}"

# Bump the patch version.
[group('cargo')]
cargo-version-bump-bugfix: (_version-bump "patch")

# Bump the minor version and reset patch.
[group('cargo')]
cargo-version-bump-minor: (_version-bump "minor")

# Bump the major version and reset minor and patch.
[group('cargo')]
cargo-version-bump-major: (_version-bump "major")

# The pure Rust SPA, built with Cargo and wasm-bindgen as forge-ci's web target builds it.
[group('cargo')]
cargo-ui-build: _ui-check-wbg
    just _cargo build --locked -p mochiba-webui-app --profile wasm-release --target wasm32-unknown-unknown
    mkdir -p dist/assets/fonts
    wasm-bindgen --target web --no-typescript --out-dir dist --out-name webui "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm-release/gatehouse-webui.wasm"
    cp webui/app/index.html webui/app/assets/app.css webui/app/assets/favicon.svg webui/app/assets/favicon.ico dist/
    cp webui/app/assets/fonts/* dist/assets/fonts/
    sh webui/provider-rum/fetch-rum-sdk.sh webui/provider-rum/rum-sdk.toml dist/assets/vendor

# Fast incremental web bundle into dist-preview/ for local previews and screenshot captures.
[group('cargo')]
cargo-ui-build-preview: _ui-check-wbg
    just _cargo build --locked -p mochiba-webui-app --profile wasm-preview --target wasm32-unknown-unknown
    mkdir -p dist-preview/assets/fonts
    wasm-bindgen --target web --no-typescript --out-dir dist-preview --out-name webui "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm-preview/gatehouse-webui.wasm"
    cp webui/app/index.html webui/app/assets/*.css webui/app/assets/favicon.svg webui/app/assets/favicon.ico dist-preview/
    cp webui/app/assets/fonts/* dist-preview/assets/fonts/

# The installed wasm-bindgen CLI must match the version Cargo.lock pins.
_ui-check-wbg:
    #!/bin/sh
    set -eu
    expected=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
    actual=$(wasm-bindgen --version)
    actual=${actual##* }
    [ "$actual" = "$expected" ] || { echo "wasm-bindgen $actual does not match Cargo.lock $expected" >&2; exit 1; }

[group('cargo')]
cargo-ui-check:
    just _cargo check --locked {{web_crates}} --target wasm32-unknown-unknown

[group('cargo')]
cargo-ui-clippy:
    just _cargo clippy --locked {{web_crates}} --target wasm32-unknown-unknown --all-targets -- -D warnings

[group('cargo')]
cargo-ui-test:
    just _cargo test --locked {{web_crates}}

[group('cargo')]
cargo-ui-e2e: cargo-ui-build cargo-ui-rum-harness-build
    just cargo-ui-e2e-rust

# Rust browser journeys consume built dist assets and a matched installed Chrome/driver.
[group('cargo')]
cargo-ui-e2e-rust *args:
    env -u GITHUB_TOKEN -u FORGEJO_TOKEN -u ACTIONS_RUNTIME_TOKEN -u VAULT_TOKEN just _cargo test --locked -p mochiba-gatehouse --test it -- browser:: --ignored --test-threads=1 "$@"

# The feature-gated diagnostic bin exercises the actual logging and RUM libraries.
[group('cargo')]
cargo-ui-rum-harness-build: _ui-check-wbg
    just _cargo build --locked -p mochiba-webui-app --bin rum-error-harness --features rum-error-harness --profile wasm-release --target wasm32-unknown-unknown
    mkdir -p "${MOCHIBA_RUM_BRIDGE_DIR:-webui/dist/rum-harness}"
    wasm-bindgen --target web --no-typescript --out-dir "${MOCHIBA_RUM_BRIDGE_DIR:-webui/dist/rum-harness}" --out-name bridge "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm-release/rum-error-harness.wasm"
    cp webui/app/examples/rum-error-assets/index.html webui/app/examples/rum-error-assets/bootstrap.js "${MOCHIBA_RUM_BRIDGE_DIR:-webui/dist/rum-harness}/"

[group('design')]
design-render:
    python3 design/build-master.py

# The development Compose stack; root .env supplies its settings and secrets stay out of the build context.
[group('image')]
image-compose-build:
    ci/internal/docker/compose/dev.sh build

[group('image')]
image-compose-run:
    ci/internal/docker/compose/dev.sh run

# Removes this development stack and its disposable application state.
[group('image')]
image-compose-down:
    ci/internal/docker/compose/dev.sh down

# Harness and orchestrator images take digest-pinned bases; the orchestrator builds in the toolchain image.
[group('image')]
image-build-codex base_image gatehouse_image npm_registry image="gatehouse-codex:dev":
    just _engine build --build-arg BASE_IMAGE="$1" --build-arg GATEHOUSE_IMAGE="$2" --build-arg NPM_CONFIG_REGISTRY="$3" \
      --tag "$4" --file ci/internal/docker/harness/codex/Dockerfile .

[group('image')]
image-build-claude base_image gatehouse_image npm_registry image="gatehouse-claude:dev":
    just _engine build --build-arg BASE_IMAGE="$1" --build-arg GATEHOUSE_IMAGE="$2" --build-arg NPM_CONFIG_REGISTRY="$3" \
      --tag "$4" --file ci/internal/docker/harness/claude/Dockerfile .

[group('image')]
image-build-opencode base_image gatehouse_image npm_registry image="gatehouse-opencode:dev":
    just _engine build --build-arg BASE_IMAGE="$1" --build-arg GATEHOUSE_IMAGE="$2" --build-arg NPM_CONFIG_REGISTRY="$3" \
      --tag "$4" --file ci/internal/docker/harness/opencode/Dockerfile .

[group('image')]
image-build-antigravity base_image gatehouse_image archive_dir sha512 image="mochiba-antigravity:dev":
    just _engine build --build-arg BASE_IMAGE="$1" --build-arg GATEHOUSE_IMAGE="$2" --build-context agy_dist="$3" --build-arg AGY_SHA512="$4" \
      --tag "$5" --file ci/internal/docker/harness/antigravity/Dockerfile .

[group('image')]
image-build-orchestrator toolchain runtime image="gatehouse-orchestrator:dev":
    just _engine build --build-arg TOOLCHAIN="$1" --build-arg RUNTIME_IMAGE="$2" \
      --tag "$3" --file ci/internal/docker/orchestrator/Dockerfile .

# Release and UI builds in the toolchain image _docker runs.
[group('docker-cargo')]
docker-cargo-build-release *args:
    just _docker cargo-build-release "$@"

[group('docker-cargo')]
docker-cargo-ui-build:
    just _docker cargo-ui-build

# The container engine the image-* and public image recipes use: CONTAINER_ENGINE, podman, then docker.
_engine +args:
    #!/bin/sh
    set -eu
    engine=${CONTAINER_ENGINE:-$(command -v podman >/dev/null 2>&1 && echo podman || echo docker)}
    command -v "$engine" >/dev/null 2>&1 || { echo "Container engine not found: $engine" >&2; exit 2; }
    exec "$engine" "$@"

[group('public')]
public-build *args:
    sh ci/public/build.sh "$@"

[group('public')]
public-test *args:
    sh ci/public/test.sh "$@"

[group('public')]
public-check:
    sh ci/public/check.sh

[group('public')]
public-tools:
    sh ci/public/tools.sh

[group('public')]
public-package:
    sh ci/public/package.sh

[group('public')]
public-ui-build:
    sh ci/public/ui-build.sh

[group('public')]
public-toolchain-build:
    just _engine build --file ci/public/docker/Dockerfile --target toolchain -t "${PUBLIC_TOOLCHAIN_IMAGE:-gatehouse-toolchain:public}" .

[group('public')]
public-image-build:
    just _engine build --file ci/public/docker/Dockerfile -t "${CONTAINER_IMAGE:-gatehouse:public}" .

[group('public')]
public-image-run *args:
    just _engine run --rm "${CONTAINER_IMAGE:-gatehouse:public}" "$@"
