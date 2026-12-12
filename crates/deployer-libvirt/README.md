# mochiba-deployer-libvirt

libvirt / QEMU provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `LibvirtConfig`).

## Responsibilities

- Provisions transient KVM domains in two mutually exclusive modes:
  - `disk_blob`: fetches a digest-pinned raw disk blob with `oras`, converts it to a private QCOW2 disk with `qemu-img`, and attaches a `cloud-localds` NoCloud `seed.iso`.
  - `image`: pulls and unpacks a digest-pinned OCI container image via `mochiba-deployer-oci` into an ext4 rootfs with `/gatehouse-worker-init` and bootstrap files, converts to QCOW2, and boots with `kernel_path` (plus optional `kernel_sha256`, `initrd_path`, `kernel_cmdline`, `disk_mib`).
- Supports optional libvirt `nwfilter` attachment, verifies domain UUID and name on `destroy`, removes only the lease's private disk directory, and enumerates managed lease domains in `list_managed`.

## Host requirements

Install `virsh`, `oras`, `qemu-img`, and either `cloud-localds` (`disk_blob` mode) or `mkfs.ext4` (`image` mode). Allowed connection URIs are `qemu:///session`, `qemu:///system`, `qemu+unix:///session`, and `qemu+unix:///system`.
