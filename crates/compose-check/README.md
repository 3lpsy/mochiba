# mochiba-compose-check

Tests for the development Compose helper `ci/internal/docker/compose/dev.sh`. The library is
empty. `tests/staging.rs` copies the real helper into a scratch checkout and runs `dev.sh build`
with stub `podman` and `git` commands, so no container engine or network is needed. Linux only.

- The staged build context holds sources, `Cargo.lock`, the `Dockerfile` and `.dockerignore`. It
  never holds `.env` files, credential files, keys, `node_modules` or `target`.
- Public registries, malformed image digests, credentials in proxy URLs and plain-HTTP Cargo
  indexes fail before the stub engine is called.

The GitHub mirror drops `ci/internal/`, so `ci/public/test.sh` skips this crate.
