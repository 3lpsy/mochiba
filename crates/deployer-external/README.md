# mochiba-deployer-external

External HTTP/mTLS provisioner bridge for on-demand Gatehouse orchestrators (`Backend` implementation for `ExternalDeployConfig`).

## Responsibilities

- Connects Gatehouse to any external compute control plane (GCP, Azure, Proxmox VE, Hetzner Cloud, bare-metal, or internal platforms) over a versioned 3-endpoint HTTPS JSON contract (`POST /v1/workers`, `DELETE /v1/workers/{lease_id}`, `GET /v1/workers`).
- Enforces HTTPS with a pinned CA bundle (`ca_file`), optional mTLS (`client_cert_file` + `client_key_file`), request-time bearer token rotation (`token_file`), no redirects, no environment proxy inheritance, bounded streaming response decoding, and pagination loop/page limits.
- Verifies zero-secret bootstrap discipline before transmitting enrollment material and retains worker slots on `DELETE` `202 Accepted` until deletion is confirmed.

## Callers

- `mochiba-workers`: registers `"kind": "external"` templates from `workers.json` and drives provisioning, teardown, and orphan reconciliation through `deployer::Backend`.

See [External HTTP/mTLS provisioner bridge](../../docs/EXTERNAL-DEPLOYER.md).
