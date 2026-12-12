# mochiba-deployer-oci

Shared OCI image layout resolver and ext4 rootfs builder for VM orchestrator deployers (`mochiba-deployer-libvirt` and `mochiba-deployer-firecracker`).

## Responsibilities

- Resolves digest-pinned OCI container images (manifest and multi-arch index) via `oras`, verifies blob digests, and extracts layers under strict entry/byte budgets without following escaping symlinks (`resolve_layers`, `extract_layers`, `extract_layers_deferred`).
- Builds private ext4 rootfs images (`prepare_oci_ext4`) with injected `/gatehouse-worker-init` and private bootstrap files under `/var/lib/mochiba/bootstrap`.
- Provides regular-file SHA-256 verification and symlink-safe directory cleanup helpers (`verify_regular_file`, `copy_and_verify_regular`, `remove_dir_all_nofollow`, `is_valid_sha256_hex`).
