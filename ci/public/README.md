# Public builds

Unsigned builds from public sources only: rustup's Rust 1.99.1, crates.io, the npm registry for
the pinned browser SDK and Docker Hub base images. They need no private service, credential or
configuration. `.github/workflows/build.yml` runs them on GitHub.

- `tools.sh` installs the toolchain `rust-toolchain.toml` names, with its WASM target, and the
  wasm-bindgen CLI at its `Cargo.lock` version under `PUBLIC_TOOLS` (default `~/.local`).
- `build.sh` builds the `gatehouse` binary (server, orchestrator and CLI) in release.
- `ui-build.sh` builds the browser bundle into `dist/`: the WASM app, its bindings, the styles
  and the pinned RUM SDK, which stays off unless a server enables it.
- `package.sh` packs the binary and the bundle (as `public/`, for `--public-dir`) into
  `target/public/gatehouse-v<version>-<arch>-linux.tar.gz`.
- `test.sh` runs every workspace test, less `mochiba-compose-check`'s where `ci/internal/` is
  absent (the GitHub mirror); `check.sh` adds formatting and strict Clippy.
- `docker/Dockerfile` builds the image from source on Debian, with the Docker CLI for the
  docker backend; `--target toolchain` stops at the build tools.

`just public-build`, `public-ui-build`, `public-package`, `public-test`, `public-check` and
`public-image-build` run the same scripts.
