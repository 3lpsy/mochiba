# Mochiba

Mochiba is a multi-user web workbench for coding agents. A gateway records threads, authorizes actions and issues short-lived grants. Workers run the selected harness in an isolated workspace. Users can continue a conversation on a replacement worker, revert to a completed turn, or fork work for a different model. The same web UI works on desktop and phone screens.

- Start the [web UI](docs/WEBUI.md) or inspect the [desktop and phone views](design/master.html).
- Register a worker or configure [on-demand worker templates](docs/WORKER-TEMPLATES.md) for Kubernetes, libvirt and Firemage.
- Configure [external secret sources](docs/SECRET-PROVIDERS.md), [HTTP and ntfy notifications](docs/NOTIFICATIONS.md), or [provider accounts](docs/PROVIDERS.md).
- Deploy the server with the [deployment guide](docs/DEPLOYMENT.md) and declare its first records in a [seed file](docs/SEEDING.md).
- Manage configuration from a client such as a Terraform provider with the [declarative API](docs/DECLARATIVE-API.md).
- Review changes, stage files and set up an optional forge connection with the [source control guide](docs/SOURCE-CONTROL.md). Schedule reusable prompts in [Workflows](docs/WORKFLOWS.md).

## Run a harness locally

The `gatehouse orchestrator` command can probe or run a harness independently of the web gateway.

```sh
just _cargo run -p mochiba-gatehouse -- orchestrator config
just _cargo run -p mochiba-gatehouse -- orchestrator probe codex
just _cargo run -p mochiba-gatehouse -- orchestrator run codex --workspace . --prompt 'Inspect this workspace'
```

Configuration flags precede the subcommand. The safe local default refuses to
launch a harness when the orchestrator itself is root; a disposable root sandbox
must opt in explicitly with `--local-allow-root`.

`probe` is credential-free. `run` creates a fresh isolated home and never imports
the orchestrator user's provider credentials. Provider login or credential assets
must be established inside that session boundary.

## Workspace shape

- `mochiba-wire`: normalized session DTOs and structural validation.
- `mochiba-orch-driver`: stable provider driver/session boundary.
- `mochiba-orch-runtime`, `mochiba-orch-runtime-local`, `mochiba-orch-docker`: backend-neutral launch
  contracts and isolated execution implementations.
- `mochiba-orch-image-ref`: shared validation for immutable container image references.
- `mochiba-orch-core`, `mochiba-orch-assets`, `mochiba-orch-config`: policy, lifecycle, materialization,
  and layered configuration.
- `orch-{claude,codex,opencode}-wire` and `orch-acp-wire` validate harness protocol messages.
- `orch-{claude,codex,opencode,antigravity}` implement the four harness adapters. [Antigravity setup](docs/ANTIGRAVITY.md)
- `mochiba-orch`: composition root and standalone CLI.

Run one component or the complete gate:

```sh
just cargo-test -p mochiba-orch-codex
just cargo-clippy -p mochiba-orch-codex
just cargo-check
```

The local Rust and WebAssembly recipes require the dependency proxy as an exported `DEPENDENCY_INDEX`. See
[orchestrator configuration](docs/ORCHESTRATOR.md) for every TOML, environment,
and CLI spelling, and [the example configuration](config/orchestrator.example.toml)
for a safe starting point.

## Container builds

Container recipes require digest-pinned, proxy-hosted base images and explicit
Cargo/npm proxy inputs. They never carry a fallback public registry:

```sh
just image-build-codex '<node-base>@sha256:<digest>' '<npm-proxy>'
just image-build-claude '<node-base>@sha256:<digest>' '<npm-proxy>'
just image-build-opencode '<node-base>@sha256:<digest>' '<npm-proxy>'
```

The orchestrator image runs unprivileged by default. A deployment that switches
local OS users must deliberately run it with the narrow UID/GID capabilities it
needs. Docker-backed deployments grant the orchestrator access to the engine;
the engine socket is explicitly rejected from every harness container.

## Build commands

Use Rust 1.99.1. `just cargo-build`, `cargo-test`, `cargo-clippy` and `cargo-check` run inside a
prepared development environment. `just docker-cargo-build-release`, `docker-cargo-test` and
`docker-cargo-check` run their twins in the forge-ci image the CI pins.
`just cargo-ui-build` builds the browser assets; `just docker-cargo-ui-build` uses that container.

The internal CI packs the server image, `gatehouse` and the web UI under
`/usr/local/share/mochiba/web` on Fedora, and a merge of `master` into `release` publishes it
signed as `mochiba:v<version>` and `latest`.

Standalone builds use only public sources: `just public-tools`, `public-build`,
`public-ui-build` and `public-package` make the release tarball, `public-test` and `public-check`
run the tests and lints, and `public-image-build` builds the runtime image ([ci/public](ci/public/README.md)).
`.github/workflows/build.yml` runs them on GitHub and publishes unsigned release assets and a
`ghcr.io` image from `v*` tags. Copy `.env.example` to `.env` for Forgejo access and the Compose stack.
