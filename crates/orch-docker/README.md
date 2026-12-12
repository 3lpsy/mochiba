# mochiba-orch-docker

`DockerBackend` runs one container per launch through the engine CLI and implements
`orch_runtime::ExecutionBackend`. `mochiba-orch-podman` wraps it; `mochiba-orch` uses it directly.

- Containers get `--cap-drop=ALL`, `no-new-privileges`, a read-only root, a noexec `/tmp` tmpfs,
  the session UID/GID, resource limits, and either no network or the configured outbound network.
  Ports publish only to 127.0.0.1. Loopback-only networking is unsupported.
- Images must be digest pinned. Bind mounts must be directories and never an engine socket.
- Each launch requires a local rootful engine without user-namespace remapping, then checks the
  created container's `UsernsMode`.
- Environment values pass through a 0600 env file in `state_directory`, removed after create,
  never through arguments.
- `with_registry_access` redeems a `RegistryPull` lease into a temporary engine config for the
  pull. That config never enters the container.
