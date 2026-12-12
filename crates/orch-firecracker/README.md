# mochiba-orch-firecracker

Firecracker microVM `ExecutionBackend` for the Gatehouse orchestrator (`BackendKind::Firecracker`).

## Responsibilities

- Booting isolated per-session Linux microVMs via Firecracker (direct or jailed) over its Unix-socket HTTP API.
- Supporting both boot source modes:
  - **OCI container image**: unpacks a digest-pinned OCI image into a private per-session ext4 rootfs paired with a pinned guest kernel.
  - **BYO kernel + drive**: validates the operator kernel and base rootfs drive and clones a private per-session writable drive copy.
- Managing per-session vsock CIDs, optional TAP devices, guest supervisor streams over vsock UDS, and PID/start-time verified orphan reconciliation.

## Callers

- `mochiba-orch` wires `FirecrackerBackend` from `FirecrackerRuntimeConfig`.
