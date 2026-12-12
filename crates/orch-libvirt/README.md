# mochiba-orch-libvirt

libvirt / QEMU execution backend for Gatehouse orchestrators (`BackendKind::Libvirt`).

## Responsibilities

- Prepares per-session VM disks from either digest-pinned OCI container images (staged, validated,
  unpacked into a private ext4/qcow2 rootfs disk with direct kernel boot) or VM disk images
  (private qcow2 overlays over a local base disk or digest-pinned OCI raw disk blob with a
  cloud-init seed ISO).
- Renders escaped transient KVM domain XML with explicit vCPU, memory, disk, network/nwfilter,
  and virtio-serial or vsock guest supervisor channel configuration.
- Supervises session execution over a bounded, UUID-verified guest control channel and cleans up
  domains, persistent definitions, disk overlays, seed media, and sockets on destroy or startup
  orphan reconciliation.

## Callers

- `crates/orch`: constructs `LibvirtBackend` from `LibvirtRuntimeConfig` when
  `orchestrator.backend = "libvirt"`.
