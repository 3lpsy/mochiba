# mochiba-deployer-kubernetes

Kubernetes and k3s provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `KubernetesConfig`).

## Responsibilities

- Creates one restricted, digest-pinned orchestrator `Pod` and immutable enrollment `Secret` per lease through the Kubernetes `core/v1` API. Reads the configured ServiceAccount token file on each request so projected token rotation works without restart.
- Supports optional `service_account`, `automount_service_account_token` (defaults to `false`; requires an explicit `service_account` when set to `true`), `runtime_class_name`, `image_pull_secrets` (up to 16), and `ephemeral_storage_mib`.
- Lists managed lease UUIDs (`list_managed`) and deletes Pods and Secrets only after verifying `mochiba.dev/managed-by=gatehouse` and lease labels using `DeleteOptions.preconditions.uid`.
