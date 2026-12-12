# mochiba-deployer

Shared trait and bootstrap contract for on-demand Gatehouse orchestrator provisioners.

## Responsibilities

- `Backend` (`provision`, `destroy`, `list_managed`): lifecycle interface implemented by each provisioner (`kubernetes`, `docker`, `podman`, `libvirt`, `firecracker`, `firemage`, `ssh`, `external`, `aws_ec2`, `boat`). Destruction is idempotent so recovery can retry after interruption, and `list_managed` reports owned compute UUIDs for startup and periodic orphan reconciliation.
- `Bootstrap`: carries the lease UUID, one-use enrollment token, control endpoint, CA bundle, and `worker.toml` configuration. Includes NoCloud user-data generation for VM backends that boot the orchestrator under the image's `gatehouse` account.
- `DeployError`: typed provisioning and validation error surface returned to `mochiba-workers`.
