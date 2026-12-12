# mochiba-orch-podman

`PodmanBackend` is `orch_docker::DockerBackend` switched to Podman's CLI dialect and reported as
`BackendKind::Podman`. It reuses the Docker backend's container hardening, process handling and
identity checks. `mochiba-orch` selects it for the `podman` backend.

- The Podman differences live in `mochiba-orch-docker`: `--read-only-tmpfs=false`, the plain
  `no-new-privileges` option, and `pull --authfile` for registry grants.
- The host identity check requires `podman info` to report a rootful, local service.
- `PodmanBackendConfig` is `orch_docker::DockerBackendConfig`.
