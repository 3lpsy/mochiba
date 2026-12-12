# mochiba-deployer-firecracker

Firecracker microVM provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `FirecrackerConfig`).

## Responsibilities

- Boots isolated direct or jailed (`jailer` with non-root UID/GID unless `allow_root = true`) Firecracker microVMs over the Firecracker Unix-socket HTTP API with a pinned kernel (`kernel_image_path`, optional `kernel_image_sha256`).
- Supports two mutually exclusive rootfs sources:
  - **OCI image** (`image`, optional `rootfs_size_mib`): unpacks a digest-pinned OCI container image via `mochiba-deployer-oci` into a private ext4 rootfs with `/gatehouse-worker-init` and bootstrap files.
  - **BYO drive** (`rootfs_image_path`, optional `rootfs_image_sha256`): copies the verified base ext4 drive and attaches a read-only ext4 seed drive with bootstrap files (`mochiba.seed=1`).
- Provisions host TAP interfaces attached to a configured `bridge` and/or flock-allocated `static_ipv4` addresses passed via kernel `ip=` boot args.
- Persists lease state under `<state_dir>/leases/`, verifies Firecracker PID and start-time via procfs before teardown, cleans up TAP devices and lease directories on `destroy`, and enumerates managed leases in `list_managed`.
