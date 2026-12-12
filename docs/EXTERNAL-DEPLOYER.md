# External HTTP/mTLS Provisioner Bridge (`external`)

The `external` deployer (`mochiba-deployer-external`) connects Gatehouse to any external compute control plane over a versioned 3-endpoint HTTPS JSON contract. Instead of embedding every cloud or hypervisor SDK inside Gatehouse, operators run a small bridge service that translates `POST`, `DELETE`, and `GET` calls into GCP Compute Engine, Azure Virtual Machines, Proxmox VE, Hetzner Cloud, bare-metal, or internal platform APIs.

## Architecture and two-layer separation

Gatehouse separates **orchestrator provisioning** from **session runtime execution**:

1. **Provisioner layer (`backend: "external"`)**: Gatehouse calls your bridge to create, destroy, and enumerate ephemeral compute hosts (`mochiba-<lease_id>`). Optional `display_provider` (for example `"proxmox"` or `"gcp"`) surfaces in `/api/v1/worker-templates` and across the WebUI as `External (<provider>)`.
2. **Session runtime layer (`worker_config_file`)**: The provisioned guest enrolls with Gatehouse using the single-use enrollment token and advertises whatever session runtime (`local`, `docker`, `podman`, `kubernetes`, `libvirt`, `firecracker`, or `firemage`) is configured inside `worker_config_file`. Because an external bridge can launch pods, VMs, or bare-metal hosts, Gatehouse does not guess `placement` for `external` templates; set `[orchestrator].placement` explicitly in `worker_config_file` when you want placement shown in the UI.
3. **Zero-secret Tier 2 egress tunneling**: Ephemeral workers provisioned through an external bridge receive only their single-use enrollment token, the Gatehouse control CA, and their orchestrator TOML. Vault credentials, SSH private keys, and provider API keys never leave Gatehouse. Outbound HTTP/HTTPS/WebSocket/SOCKS5 traffic, Git SSH signing, and `TunnelRoute::Gatehouse` service tunnels flow back over the worker's mTLS control channel to Gatehouse's `mochiba-egress-engine`.

## Configuration (`workers.json`)

Add a template whose `backend.kind` is `"external"`:

```json
{
  "id": "proxmox-vm",
  "profile_id": "01900000-0000-7000-8000-000000000001",
  "capacity": 4,
  "lifetime_seconds": 3600,
  "worker_config_file": "/etc/gatehouse/proxmox-worker.toml",
  "description": "External bridge provisioning Proxmox VE virtual machines.",
  "backend": {
    "kind": "external",
    "endpoint": "https://provisioner.internal:8443/proxmox",
    "ca_file": "/etc/gatehouse/bridge-ca.pem",
    "token_file": "/run/secrets/bridge-bearer-token",
    "client_cert_file": "/etc/gatehouse/bridge-client.pem",
    "client_key_file": "/etc/gatehouse/bridge-client.key",
    "timeout_secs": 60,
    "display_provider": "proxmox",
    "provider_config": {
      "node": "pve1",
      "template_vmid": 9000,
      "storage": "local-zfs",
      "bridge": "vmbr1"
    }
  }
}
```

### Field reference and validation bounds

Unknown JSON fields are rejected (`deny_unknown_fields`).

| Field | Required | Constraints | Description |
| --- | --- | --- | --- |
| `kind` | Yes | `"external"` | Selects `mochiba-deployer-external`. |
| `endpoint` | Yes | `https://` URL, max 2,048 bytes, no userinfo, query, fragment, `..`, `//`, control chars, or whitespace | Base URL of the bridge. Optional path prefixes (such as `/proxmox`) are preserved. |
| `ca_file` | Yes | Clean absolute path, non-empty PEM bundle <= 1 MiB | Pinned CA bundle for verifying the bridge's TLS certificate. System/WebPKI CAs are never used. |
| `token_file` | Yes | Clean absolute path, non-empty ASCII graphic token <= 64 KiB (leading/trailing whitespace trimmed) | Re-read on every request to send `Authorization: Bearer <token>` with zero-restart rotation. |
| `client_cert_file` | Optional | Clean absolute path, PEM <= 256 KiB | Client certificate for mTLS. Must be paired with `client_key_file`. |
| `client_key_file` | Optional | Clean absolute path, PEM <= 256 KiB | Client private key for mTLS. Must be paired with `client_cert_file`. |
| `timeout_secs` | Optional | Integer `5..=300`, default `60` | Per-request timeout. Connect timeout is clamped to `min(10, timeout_secs)`. |
| `display_provider` | Optional | Trimmed ASCII `1..=32` bytes, starts/ends alphanumeric, `[A-Za-z0-9 ._-]`, no double spaces | Optional provider label surfaced in `/api/v1/worker-templates` and WebUI (`External (<provider>)`). |
| `provider_config` | Optional | Opaque JSON value, serialized size <= 16 KiB, max nesting depth `16` | Forwarded verbatim in `POST /v1/workers`. Redacted from `Debug` output and never logged by Gatehouse. |

## Versioned v1 HTTP Contract

All endpoints live under `{endpoint}/v1/workers`. When `endpoint` includes a path prefix (for example `https://bridge.internal/gcp/us-central1-a`), Gatehouse appends `/v1/workers` beneath that prefix (`https://bridge.internal/gcp/us-central1-a/v1/workers`).

> [!IMPORTANT]
> `DELETE /v1/workers/{lease_id}` and `GET /v1/workers` do not send `provider_config` or `template_id`. If one bridge serves multiple templates (for example different GCP zones, Azure resource groups, or Hetzner locations), assign each template a distinct `endpoint` path prefix (such as `/templates/gcp-us-central1-a`) or maintain durable server-side lease-to-location state keyed by `lease_id` and template scope.

Every request includes:
- `Authorization: Bearer <token>` (read fresh from `token_file`).
- Optional mTLS client certificate (`client_cert_file` + `client_key_file`).

### 1. Provision a worker: `POST {endpoint}/v1/workers`

Creates compute for one worker lease and injects its bootstrap payload.

**Request headers:**
- `Authorization: Bearer <token>`
- `Content-Type: application/json`
- `Idempotency-Key: <lease_id>` (canonical lowercase hyphenated UUID)

**Request body:**

```json
{
  "lease_id": "01960000-0000-7000-8000-000000000501",
  "machine_name": "mochiba-01960000-0000-7000-8000-000000000501",
  "bootstrap": {
    "endpoint": "https://gateway.example:8443",
    "server_ca": "-----BEGIN CERTIFICATE-----\n...\n-----END CERTIFICATE-----\n",
    "token": "<single-use-enrollment-token>",
    "orchestrator_config": "[orchestrator]\nbackend = \"docker\"\n..."
  },
  "provider_config": {
    "node": "pve1"
  }
}
```

`provider_config` is omitted when not set on the template.

**Idempotency:** If a worker for the same `lease_id` already exists and matches this template, treat the retry as idempotent and return `200`, `201`, or `202`. Return `409 Conflict` only if a conflicting resource owns the same identity.

**Response status mapping:**

| Status | Gatehouse result | Behavior |
| --- | --- | --- |
| `200 OK`, `201 Created`, `202 Accepted` | `Ok(())` | Lease advances to `Enrolling` while Gatehouse waits for the guest orchestrator to enroll and heartbeat. |
| `409 Conflict` | `DeployError::Conflict` | Lease fails with conflict; Gatehouse schedules teardown. |
| Any other status (including `3xx`, `401`, `403`, `429`, `5xx`) | `DeployError::Unavailable` | Provision attempt fails; Gatehouse keeps the slot until cleanup confirms the resource is gone. |

### 2. Destroy a worker: `DELETE {endpoint}/v1/workers/{lease_id}`

Terminates the compute instance and removes any associated bootstrap metadata, cloud-init media, or transient disks for `{lease_id}`.

**Ownership verification requirement:** Because Gatehouse schedules a cleanup `DELETE` after any failed `POST /v1/workers` attempt (including `409 Conflict` when a pre-existing unowned resource already uses `mochiba-<lease_id>`), bridges **must** verify resource ownership metadata (for example both `mochiba-managed=true` and `mochiba-lease-id=<lease_id>` labels/tags, plus template scope when sharing a bridge) before terminating any resource. Never delete a resource solely by name. If a resource matches `mochiba-<lease_id>` without verified ownership tags, refuse deletion and return `409 Conflict`.

**Request headers:**
- `Authorization: Bearer <token>`

**Response status mapping:**

| Status | Gatehouse result | Behavior |
| --- | --- | --- |
| `200 OK`, `204 No Content`, `404 Not Found` | `Ok(())` | Resource is confirmed gone; Gatehouse releases the worker slot and marks the lease `Released`. |
| `202 Accepted` | `DeployError::Unavailable` | Teardown is still in progress. Gatehouse **retains the worker slot** and retries `DELETE` until the bridge confirms completion with `200`, `204`, or `404`. |
| `409 Conflict` | `DeployError::Conflict` | Ownership mismatch or unowned name collision; bridge refused destructive action and Gatehouse retains the slot for operator inspection or retry. |
| Any other status | `DeployError::Unavailable` | Cleanup retries on the controller's reconciliation loop. |

> [!IMPORTANT]
> Returning `202 Accepted` on `DELETE` intentionally maps to `DeployError::Unavailable` so Gatehouse never releases a worker's capacity slot prematurely while cloud compute is still draining or deleting.

### 3. List managed workers: `GET {endpoint}/v1/workers`

Enumerates live workers owned by this bridge template so Gatehouse can sweep orphans that outlived their database lease.

**Query parameter:**
- Optional `cursor=<opaque>` copied verbatim from the previous page's `next` field (URL-encoded by Gatehouse).

**Response body (`200 OK`, `application/json`, max 1 MiB per page):**

```json
{
  "items": [
    { "lease_id": "01960000-0000-7000-8000-000000000501" },
    { "lease_id": "01960000-0000-7000-8000-000000000502" }
  ],
  "next": "eyJvZmZzZXQiOjEwMH0="
}
```

Set `"next": null` or omit `"next"` on the final page.

**Strict reconciliation guards (fail closed on violation):**
- Only `200 OK` is accepted.
- The entire multi-page enumeration shares an aggregate wall-clock deadline equal to `timeout_secs` (so slow bridges cannot stall worker reconciliation).
- Every `items[].lease_id` must be a canonical 36-character lowercase hyphenated non-nil UUID. Any malformed, uppercase, or nil UUID aborts the sweep (`DeployError::Unavailable`).
- Cursors must be non-empty, <= 1,024 bytes, contain no control characters, and never repeat within a sweep (loop detection).
- Pagination stops and fails closed after `100` pages (`MAX_LIST_PAGES`) or `10,000` total items (`MAX_LIST_ITEMS`).
- Duplicate `lease_id` entries across pages are deduplicated automatically.
- Gatehouse only reaps unreferenced UUIDv7 leases older than its 60-second grace window.

## Guest bootstrap flow

The bridge delivers the four fields of `bootstrap` to the provisioned guest (via cloud-init `write_files`, instance metadata/user-data, or a private seed disk):

1. Write three `0400`-mode files owned by the unprivileged worker user (for example `gatehouse:gatehouse`):
   - `/var/lib/mochiba/bootstrap/token` <- `bootstrap.token`
   - `/var/lib/mochiba/bootstrap/ca.pem` <- `bootstrap.server_ca`
   - `/var/lib/mochiba/bootstrap/worker.toml` <- `bootstrap.orchestrator_config`
2. Run enrollment once and delete the single-use token immediately after:
   ```sh
   gatehouse orchestrator enroll \
     --endpoint "$BOOTSTRAP_ENDPOINT" \
     --server-ca /var/lib/mochiba/bootstrap/ca.pem \
     --bootstrap-token-file /var/lib/mochiba/bootstrap/token \
     --machine-name "$MACHINE_NAME" \
     --identity-dir /var/lib/mochiba-worker/identity
   rm -f /var/lib/mochiba/bootstrap/token
   ```
3. Start the orchestrator daemon with `GATEHOUSE_ORCH_CONFIG=/var/lib/mochiba/bootstrap/worker.toml`:
   ```sh
   exec gatehouse orchestrator daemon --identity-dir /var/lib/mochiba-worker/identity
   ```

The guest generates its own mTLS machine keypair locally during `enroll`. No private machine key is ever generated by Gatehouse or the bridge.

## Security model

### Client guarantees enforced by `mochiba-deployer-external`
- **HTTPS only**: `endpoint` must use `https://` and `ClientBuilder::https_only(true)` is enforced on every request.
- **Pinned CA**: `tls_built_in_root_certs(false)` prevents fallback to host or WebPKI roots; only certificates in `ca_file` are trusted.
- **Optional mTLS**: `client_cert_file` and `client_key_file` are validated as a pair and loaded into `Zeroizing` memory.
- **Zero-restart credential rotation**: `token_file` and TLS files are re-read at request time with `Zeroizing` buffers and `set_sensitive(true)` on `Authorization`.
- **No redirects and no environment proxies**: `redirect::Policy::none()` and `no_proxy()` block bearer token or bootstrap leakage via `3xx` redirects or `HTTPS_PROXY` hijacking.
- **Bounded responses**: Streaming reads cap every response body at 1 MiB (checking both `Content-Length` and incremental chunk totals).
- **Zero-secret enforcement**: `bootstrap.ensure_zero_secret()` runs before any outbound request, rejecting private key material in `orchestrator_config` or `server_ca`.
- **Metadata-only logging**: Tracing logs record only `lease_id`, HTTP status, page number, and error class; tokens, private keys, `provider_config`, bootstrap payloads, and response bodies are never logged.

### Bridge-side hardening checklist
- Terminate TLS with a private CA certificate matching `ca_file` and prefer mTLS (`client_cert_file`/`client_key_file`) in addition to constant-time bearer token verification.
- Isolate each template's bridge namespace or resource tags/labels (for example `mochiba-template=<id>` and `mochiba-lease-id=<uuid>`) so `GET /v1/workers` and `DELETE /v1/workers/{lease_id}` can never touch unrelated cloud resources.
- Restrict guest network egress so workers can reach Gatehouse's gRPC endpoint while blocking cloud metadata services (`169.254.169.254`) and the bridge API itself.
- Never log the `bootstrap.token` field or raw request bodies in bridge access logs.
- Scrub or delete temporary cloud-init / user-data payloads on `DELETE` and after guest enrollment where supported.

## Reference configurations and adapter patterns

### Google Cloud Platform (Compute Engine)

**Template snippet (`workers.json`):**

```json
{
  "id": "gcp-c3-docker",
  "profile_id": "01900000-0000-7000-8000-000000000001",
  "capacity": 4,
  "lifetime_seconds": 3600,
  "worker_config_file": "/etc/gatehouse/docker-vm-worker.toml",
  "description": "Ephemeral GCE VM running Docker sessions.",
  "backend": {
    "kind": "external",
    "endpoint": "https://gcp-bridge.internal:8443/templates/gcp-c3-docker",
    "ca_file": "/etc/gatehouse/bridge-ca.pem",
    "token_file": "/run/secrets/gcp-bridge-token",
    "client_cert_file": "/etc/gatehouse/bridge-client.pem",
    "client_key_file": "/etc/gatehouse/bridge-client.key",
    "display_provider": "gcp",
    "provider_config": {
      "project": "my-gcp-project",
      "zone": "us-central1-a",
      "machine_type": "c3-standard-4",
      "source_image": "projects/my-gcp-project/global/images/gatehouse-worker-v1",
      "subnetwork": "regions/us-central1/subnetworks/mochiba-workers",
      "service_account": "none",
      "spot": true
    }
  }
}
```

**Adapter mapping:**
- `POST /v1/workers`: Insert GCE instance named `machine_name` (`mochiba-<lease_id>`) with labels `mochiba-managed=true` and `mochiba-lease-id=<lease_id>`, no attached GCP service account (preventing metadata credential theft), `shieldedInstanceConfig` enabled, and cloud-init `user-data` carrying the bootstrap files. Use `requestId = lease_id` on `instances.insert` for native GCP idempotency. Return `202` once the operation is accepted or `201` once running.
- `DELETE /v1/workers/{lease_id}`: Resolve the target project/zone from the template endpoint path prefix or durable bridge state, then call `instances.get` on `mochiba-<lease_id>`. If GCE returns `404`, return `404`. Verify the instance has both labels `mochiba-managed=true` and `mochiba-lease-id=<lease_id>`; if not, return `409 Conflict` without deleting. Otherwise call `instances.delete`; return `202` while the operation is still running and `204` once `instances.get` returns `404`.
- `GET /v1/workers`: Call `instances.list` for the template's scoped project/zone filtered by `labels.mochiba-managed=true`, returning each instance's `labels.mochiba-lease-id` using `pageToken` as `cursor`.

### Microsoft Azure (Virtual Machines)

**Template snippet (`workers.json`):**

```json
{
  "id": "azure-d4s-docker",
  "profile_id": "01900000-0000-7000-8000-000000000001",
  "capacity": 4,
  "lifetime_seconds": 3600,
  "worker_config_file": "/etc/gatehouse/docker-vm-worker.toml",
  "description": "Ephemeral Azure VM running Docker sessions.",
  "backend": {
    "kind": "external",
    "endpoint": "https://azure-bridge.internal:8443/templates/azure-d4s-docker",
    "ca_file": "/etc/gatehouse/bridge-ca.pem",
    "token_file": "/run/secrets/azure-bridge-token",
    "display_provider": "azure",
    "provider_config": {
      "subscription_id": "00000000-0000-0000-0000-000000000000",
      "resource_group": "mochiba-workers-rg",
      "location": "eastus2",
      "vm_size": "Standard_D4s_v5",
      "image_id": "/subscriptions/.../galleries/mochiba/images/worker/versions/1.0.0",
      "subnet_id": "/subscriptions/.../subnets/workers"
    }
  }
}
```

**Adapter mapping:**
- `POST /v1/workers`: Create NIC and VM named `machine_name` in `resource_group` with tags `mochiba-managed=true` and `mochiba-lease-id=<lease_id>`, `osProfile.customData` (base64 cloud-init), `deleteOption: "Delete"` on OS disk and NIC, and no managed identity assigned. Return `201` or `202`.
- `DELETE /v1/workers/{lease_id}`: Resolve the template's subscription and `resource_group` from the endpoint path prefix or durable bridge state, then fetch VM `mochiba-<lease_id>`. Return `404` if absent. Verify both tags `mochiba-managed=true` and `mochiba-lease-id=<lease_id>` before calling VM deletion (`forceDeletion=true`) and verifying NIC/disk removal; return `409 Conflict` if an unowned VM has that name. Return `202` while `provisioningState == "Deleting"`, and `204` or `404` once gone.
- `GET /v1/workers`: List VMs in the template's scoped `resource_group` tagged `mochiba-managed=true`, returning each VM's `mochiba-lease-id` tag and mapping Azure `nextLink` continuation tokens into opaque `cursor` tokens.

### Proxmox VE

**Template snippet (`workers.json`):**

```json
{
  "id": "proxmox-vm",
  "profile_id": "01900000-0000-7000-8000-000000000001",
  "capacity": 4,
  "lifetime_seconds": 3600,
  "worker_config_file": "/etc/gatehouse/docker-vm-worker.toml",
  "description": "External bridge provisioning Proxmox VE virtual machines.",
  "backend": {
    "kind": "external",
    "endpoint": "https://pve-bridge.internal:8443/proxmox",
    "ca_file": "/etc/gatehouse/bridge-ca.pem",
    "token_file": "/run/secrets/pve-bridge-token",
    "client_cert_file": "/etc/gatehouse/bridge-client.pem",
    "client_key_file": "/etc/gatehouse/bridge-client.key",
    "display_provider": "proxmox",
    "provider_config": {
      "node": "pve1",
      "template_vmid": 9000,
      "pool": "mochiba-workers",
      "storage": "local-zfs",
      "snippets_storage": "local",
      "cores": 4,
      "memory_mib": 8192
    }
  }
}
```

**Adapter mapping:**
- `POST /v1/workers`: Clone `template_vmid` into `pool` with VM name `machine_name`, tag `mochiba`, and description/notes marker `mochiba-lease-id=<lease_id>`, write a private cloud-init snippet (`cicustom: user=local:snippets/mochiba-<lease_id>.yaml`) containing the bootstrap files, and start the VM. Check existing VMs in `pool` by name before cloning for idempotency; if an untagged VM already holds `machine_name`, return `409 Conflict`.
- `DELETE /v1/workers/{lease_id}`: Locate the VM named `mochiba-<lease_id>` in the template's scoped `pool` (resolved from the endpoint path prefix `/proxmox` or durable bridge state). If absent, return `404`. Verify the VM carries both the `mochiba` tag and `mochiba-lease-id=<lease_id>` ownership marker; if not, return `409 Conflict` without stopping or deleting it. Otherwise stop and purge (`purge=1&destroy-unreferenced-disks=1`) the VM and delete its cloud-init snippet. Return `204` once the Proxmox UPID task succeeds (or `202` while stopping/destroying).
- `GET /v1/workers`: List QEMU VMs in the template's scoped `pool`, filter strictly to VMs carrying the `mochiba` tag, verify the `mochiba-<uuid>` name matches the ownership marker, and return their `lease_id` values.

### Hetzner Cloud

**Template snippet (`workers.json`):**

```json
{
  "id": "hetzner-cx32",
  "profile_id": "01900000-0000-7000-8000-000000000001",
  "capacity": 4,
  "lifetime_seconds": 3600,
  "worker_config_file": "/etc/gatehouse/docker-vm-worker.toml",
  "description": "Ephemeral Hetzner Cloud server running Docker sessions.",
  "backend": {
    "kind": "external",
    "endpoint": "https://hcloud-bridge.internal:8443/templates/hetzner-cx32",
    "ca_file": "/etc/gatehouse/bridge-ca.pem",
    "token_file": "/run/secrets/hcloud-bridge-token",
    "display_provider": "hetzner",
    "provider_config": {
      "server_type": "cx32",
      "location": "nbg1",
      "image": "ubuntu-24.04",
      "network_id": 123456,
      "firewall_ids": [78901]
    }
  }
}
```

**Adapter mapping:**
- `POST /v1/workers`: Call `POST https://api.hetzner.cloud/v1/servers` with `name: machine_name`, `labels: {"mochiba-managed": "true", "mochiba-lease-id": "<lease_id>"}`, `public_net: {"enable_ipv4": false, "enable_ipv6": false}` (when using a private Hetzner Network + NAT/WireGuard to Gatehouse), and cloud-init `user_data`. If a server with labels `mochiba-managed=true,mochiba-lease-id=<lease_id>` already exists, return `200`; if an unowned server already holds `machine_name`, return `409 Conflict`.
- `DELETE /v1/workers/{lease_id}`: Look up the server in the template's scoped Hetzner project (resolved from the endpoint path prefix or durable bridge state) using label selector `mochiba-managed=true,mochiba-lease-id=<lease_id>`. Also check whether an unowned server with name `mochiba-<lease_id>` exists without those labels and return `409 Conflict` if so. Otherwise call `DELETE /v1/servers/{id}` and return `204` (or `404` if absent, `202` if the delete action is still `running`).
- `GET /v1/workers`: Paginate `GET /v1/servers?label_selector=mochiba-managed=true&page=<n>` for the template's scoped project using the page number as `cursor`, returning each server's `labels["mochiba-lease-id"]`.
