# mochiba-deployer-firemage

Firemage provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `FiremageConfig`).

## Responsibilities

- Creates a jailed Firemage Job with a private disk per lease through the Firemage HTTP API after verifying API identity, `firemage-only` network mode, catalog egress policy, upstream proxy routes, and the `mochiba-control` TCP tunnel.
- Supports three mutually exclusive rootfs sources paired with a catalog `kernel` and optional `boot_args`:
  - **OCI image**: digest-pinned `image` plus `disk_mib` (`256..=65536`).
  - **Remote rootfs**: `rootfs_remote` (`https` URL plus 64-hex `sha256`).
  - **Local rootfs**: `rootfs_local_path` (clean absolute path on the Firemage host).
- Installs the single-use enrollment token, CA bundle, and orchestrator configuration as private guest seed secrets; `destroy` removes the VM before deleting its secrets, and `list_managed` enumerates owned `mochiba-<uuid>` VMs for orphan reconciliation.

See [on-demand orchestrators](../../docs/WORKER-TEMPLATES.md#firemage).
