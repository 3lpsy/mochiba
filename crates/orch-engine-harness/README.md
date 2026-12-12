# orch-engine-harness

A test binary, not a library. It is the bundle harness behind CI's `test-engines` gate and runs
the container isolation round trip against real rootful Docker and Podman in a disposable Linux
guest.

- `orch-engine-harness --request PATH` reads a schema 1 JSON request (64 KiB at most) naming the
  cases (`docker`, `podman`), a work root and a results file directly inside it.
- Each case imports an offline image built from this static binary and runs it through
  `orch_docker::DockerBackend` as UID 10001 with networking off and resource limits. The fixture
  must see a read-only root and no engine socket, and echo its stdin line.
- Cleanup counts toward the result, and no container, image or case file may survive.
- Engines run through `sudo -n`, by way of a link named after the engine that re-enters this
  binary. The `fixture` argument selects the in-container mode.
