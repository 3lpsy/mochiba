# mochiba-deployer-container

Single-host Docker and Podman provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `ContainerDeployer`).

## Responsibilities

- Launches hardened ephemeral orchestrator containers on a local Docker or Podman engine from digest-pinned OCI images (`ref@sha256:<64-hex>`).
- Enforces container isolation and limits: `--restart=no`, `--cap-drop=ALL`, `--security-opt=no-new-privileges:true`, `--read-only`, size-bounded `/tmp` (`rw,noexec,nosuid,nodev,size=256m`) and `/var/lib/mochiba` (`rw,nosuid,nodev,mode=0700,uid=10001,gid=10001,size=<half memory_mib clamped 32..=4096>m`) tmpfs mounts, non-root `--user 10001:10001`, `--cpus`, `--memory`, `--pids-limit`, and `--read-only-tmpfs=false` on Podman.
- Stages only non-secret bootstrap files (`ca.pem`, `worker.toml`) into a private `0700` host directory (`<state_dir>/mochiba-<uuid>`) with `0400` files created via `O_NOFOLLOW` and mounted read-only at `/seed`. Delivers the one-use enrollment token solely over `exec -i` stdin into a `0600` container FIFO so the token is never written to host disk, never stays in `/seed`, and is deleted immediately after `gatehouse orchestrator enroll`.
- Supports optional private `registry_auth_file` pulls (`podman pull --authfile` or a temporary `0700` Docker `--config` directory `<state_dir>/.auth-mochiba-<uuid>` deleted immediately after pull and covered by crash orphan cleanup), rejecting symlinks, FIFOs, and non-regular files before opening.
- Rejects `egress_placement = "orchestrator"` to preserve zero-secret Tier 2 Gatehouse egress alignment.
- Verifies `mochiba.dev/managed-by=gatehouse`, `mochiba.dev/lease=<uuid>`, and `mochiba.dev/engine=<docker|podman>` labels before removing containers by immutable container ID, and reconciles engine-scoped containers plus leftover seed and auth directories in `list_managed`.

## Host UID Alignment

Host seed files (`ca.pem`, `worker.toml`) are written as mode `0400` inside a `0700` directory owned by the Gatehouse process while containers execute as `--user 10001:10001`. Run Gatehouse as UID/GID `10001` (or rootless Podman UID mapping matching the host user) so the container can read `/seed/*` read-only without relaxing host file permissions.

## Testing

All unit tests run offline using a mocked `ContainerCommandRunner` without requiring a live Docker or Podman daemon.
