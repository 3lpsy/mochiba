# On-demand orchestrators

A template binds one compute provisioner backend and an orchestrator configuration (`worker_config_file`) to a Gatehouse profile. Pass `gatehouse server run --worker-templates /etc/gatehouse/workers.json` or set `GATEHOUSE_WORKER_TEMPLATES`. Without templates, enrolled orchestrators continue to serve sessions. The external CLI flags, environment variable, JSON keys, and `/api/v1/worker-*` routes keep their `worker` names for compatibility.

## Two-layer model

Each template exposes two independent layers to the API and WebUI:

1. **Provisioner backend** (`backend`): `kubernetes`, `docker`, `podman`, `libvirt`, `firecracker`, `firemage`, `ssh`, `external`, `aws_ec2`, or `boat`. This creates and destroys the ephemeral host (pod, container, VM, SSH target, or external compute instance) where the orchestrator runs. For `external` templates, optional `display_provider` identifies the upstream provider (for example `proxmox`, `gcp`, `azure`, or `hetzner`).
2. **Session runtime** (`runtime_backend` and `placement`): read automatically from `worker_config_file` (`[orchestrator].backend` and optional `[orchestrator].placement`). When `placement` is omitted, Kubernetes templates default to `kubernetes_pod`, Docker and Podman templates default to `shared_container`, VM, AWS EC2, and boat.dev templates default to `virtual_machine`, SSH templates default to `host`, and `external` templates leave `placement` unset until configured explicitly in `worker_config_file`. Optional `description` (up to 160 characters) adds a short operator summary.
3. **Zero-secret Tier 2 egress tunneling**: Ephemeral JIT workers run a stateless local egress forwarder (`RuntimeCapability::EgressTunnel`) that multiplexes outbound HTTP/HTTPS/WebSocket/SOCKS5 traffic, Git SSH agent signing requests, and `TunnelRoute::Gatehouse` service tunnels over the worker's mTLS control channel to Gatehouse. Under `EgressPlacement::Auto` or `EgressPlacement::Gatehouse`, Gatehouse executes `mochiba-egress-engine` and resolves Vault `egress:<slot>` / `git-ssh:<slot>` credentials server-side so zero secret values or private keys ever reach the ephemeral worker pod, container, VM, SSH target, or external compute instance.

Provisioning and session execution compose freely. For example:
- A `kubernetes` template with `worker_config_file` set to `backend = "local"` runs harnesses as local processes inside the ephemeral orchestrator pod.
- A `docker` or `podman` template with `worker_config_file` set to `backend = "local"` runs harnesses inside a hardened single-host orchestrator container (`shared_container` placement).
- A `kubernetes` template with an explicit `service_account`, `automount_service_account_token = true`, and `backend = "kubernetes"` lets the ephemeral orchestrator launch per-session Kubernetes pods.
- A `libvirt` or `firecracker` VM template with `backend = "docker"`, `"podman"`, `"bwrap"`, or `"local"` runs containerized, rootless Bubblewrap, or local sessions inside the ephemeral VM.
- A `firemage` template with `backend = "firemage"` runs a session-bound Firemage microVM orchestrator.
- An `ssh` template with `backend = "local"`, `"docker"`, or `"podman"` runs an ephemeral zero-secret orchestrator daemon on a remote Linux or macOS host over hardened OpenSSH.
- An `external` template delegates host provisioning to any HTTPS/mTLS bridge (GCP, Azure, Proxmox VE, Hetzner Cloud, or internal compute APIs) while keeping the same enrollment and session-runtime contract.
- An `aws_ec2` template with `backend = "docker"`, `"podman"`, or `"local"` launches an ephemeral AWS EC2 instance over native SigV4 HTTPS with zero-secret `EgressPlacement::Gatehouse` tunneling.
- A `boat` template with `backend = "local"` runs a cloud `boat.dev` microVM orchestrator with zero-secret Tier 2 Gatehouse egress (`EgressPlacement::Gatehouse`).

In the new-session setup, choose a profile and an on-demand orchestrator template. Choose a scratch workspace for portable file checkpoints on a supported runtime, or a profile folder for access to the configured directory. Sending the first message reserves compute, waits for enrollment and the first live heartbeat, then starts the session. The orchestrator is private to that user and session; ending the session releases it. In a completed turn's actions, **Fork**, **Revert**, and **Delegate** can provision a fresh orchestrator from templates matching the source profile (delegation child targets accept either `machine_id` or `worker_template_id`, releasing leases automatically if a child fails or expires). Authorized sessions with the `mochiba_launch_orchestrator_session` MCP tool enabled can also launch JIT child orchestrators from allowlisted templates (see [Mochiba MCP Agent Tools](AGENT-TOOLS.md)). Choose **Include workspace files** to restore a captured scratch workspace. An administrator can also start a general-purpose on-demand orchestrator in Settings -> Orchestrators, then release it there. All leases expire, including unused orchestrators and interrupted launches.

## Configuration

```json
{
  "endpoint": "https://gateway.example:8443",
  "server_ca_file": "/etc/gatehouse/control-ca.pem",
  "templates": [
    {
      "id": "development",
      "profile_id": "01900000-0000-7000-8000-000000000001",
      "capacity": 4,
      "lifetime_seconds": 7200,
      "worker_config_file": "/etc/gatehouse/development.toml",
      "description": "Kubernetes pod orchestrator running local sessions",
      "backend": {
        "kind": "kubernetes",
        "api": "https://kubernetes.default.svc",
        "namespace": "coding-workers",
        "token_file": "/var/run/secrets/kubernetes.io/serviceaccount/token",
        "ca_file": "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt",
        "image": "registry.example/worker@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "cpu_millis": 2000,
        "memory_mib": 4096
      }
    }
  ]
}
```

Use your actual image digest, enabled profile ID and gRPC endpoint. Template files are read at startup. Give a replacement backend a new template ID and retain the original config until its leases are released. Cleanup checks the original backend fingerprint before calling a compute provider.

Set the guest's orchestrator data directory, session home and allowed workspace roots in `worker_config_file`. Use writable paths below `/var/lib/mochiba` on Kubernetes, Docker, and Podman, or `/var/lib/mochiba-worker` in a VM guest. The profile's workspace root must exist there. Harness executables belong in the image.

## Docker and Podman

Single-host `docker` and `podman` templates (`mochiba-deployer-container`) launch one hardened ephemeral orchestrator container per lease using the local engine CLI (`/usr/bin/docker` or `/usr/bin/podman`, overridable via `binary`).

```json
{
  "kind": "docker",
  "image": "registry.example/worker@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "state_dir": "/var/lib/gatehouse/containers",
  "cpu_millis": 2000,
  "memory_mib": 4096,
  "pids_limit": 512,
  "network": "mochiba-workers",
  "registry_auth_file": "/run/secrets/registry-auth.json",
  "extra_hosts": ["gateway.internal:10.0.0.5"],
  "egress_placement": "gatehouse"
}
```

Use `"kind": "podman"` with the same schema for Podman.

Fields:
- `binary`: optional clean absolute path to the engine binary (defaults to `/usr/bin/docker` or `/usr/bin/podman`).
- `image`: digest-pinned OCI image (`ref@sha256:<64-hex>`) containing `/bin/sh`, `gatehouse`, and the configured harness binaries.
- `state_dir`: private (`0700`, owned by the Gatehouse UID, non-symlink, no `,` or `"`) host directory where per-lease bootstrap directories are staged.
- `cpu_millis`: CPU limit in millicores (`10..=64000`, passed to `--cpus`).
- `memory_mib`: memory limit in MiB (`64..=262144`, passed to `--memory`).
- `pids_limit`: optional process limit (`32..=65536`, default `512`, passed to `--pids-limit`).
- `network`: optional named container network (strict ASCII alphanumeric, `_`, `.`, `-` starting with alphanumeric; rejects `host`, `none`, `,`, `=`, `:`, and `/`).
- `registry_auth_file`: optional clean absolute path to a private (`0600`, regular non-FIFO file, single hardlink, owned by the Gatehouse UID, max 1 MiB) Docker/OCI auth JSON file. Podman runs `pull --authfile <path>`; Docker stages a temporary `0700` `<state_dir>/.auth-mochiba-<uuid>/config.json` (`0600`) passed via `--config` and removes it immediately after `pull`.
- `extra_hosts`: optional list (max 16) of `<dns-hostname>:(host-gateway|<ip>)` entries passed via `--add-host`.
- `egress_placement`: optional `auto` or `gatehouse` (rejects `orchestrator`). Keep Tier 2 credentialless egress (`EgressPlacement::Gatehouse` / `gatehouse_egress_tunnel`) in Gatehouse; `worker_config_file` with Tier 1 `egress_credential_injection` or `tls_interception` is rejected.

Security and operational notes:
- Containers run with `--restart=no`, `--cap-drop=ALL`, `--security-opt=no-new-privileges:true`, `--read-only`, `--tmpfs /tmp:rw,noexec,nosuid,nodev,size=256m`, `--tmpfs /var/lib/mochiba:rw,nosuid,nodev,mode=0700,uid=10001,gid=10001,size=<half memory_mib clamped 32..=4096>m`, `--user 10001:10001`, and `--read-only-tmpfs=false` on Podman.
- Only non-secret bootstrap files (`ca.pem`, `worker.toml`) are written with `O_NOFOLLOW` at mode `0400` inside `<state_dir>/mochiba-<uuid>` (`0700`) and mounted read-only at `/seed`. The single-use enrollment token is delivered over `exec -i` stdin into a `0600` FIFO inside `/var/lib/mochiba`, so it is never written to host disk, never stays in `/seed`, and is deleted by `rm -f /var/lib/mochiba/token` immediately after `gatehouse orchestrator enroll` before `exec gatehouse orchestrator daemon`.
- Because host seed files are mode `0400` inside a `0700` directory and the container runs as UID/GID `10001:10001`, run Gatehouse under UID/GID `10001` (or rootless Podman UID mapping matching the host user) so the container can read `/seed/*` without relaxing host permissions.
- Destruction verifies `mochiba.dev/managed-by=gatehouse`, `mochiba.dev/lease=<uuid>`, and `mochiba.dev/engine=<docker|podman>` via container inspect, removes by immutable container ID, and deletes `<state_dir>/.auth-mochiba-<uuid>` and `<state_dir>/mochiba-<uuid>` independently without following symlinks.

## Kubernetes

Kubernetes and K3s need namespace-scoped `get`, `list`, `create` and `delete` on Pods and Secrets in a dedicated worker namespace. Exclude other workloads from the namespace and use its cluster admission policy to restrict worker images and network access. The image must contain a POSIX shell and `gatehouse` in PATH.

Optional Kubernetes backend fields:
- `service_account`: explicit ServiceAccount name for the orchestrator Pod (DNS subdomain).
- `automount_service_account_token`: defaults to `false`; setting `true` requires an explicit `service_account`, allowing an on-demand orchestrator running Kubernetes session pods to mount a scoped ServiceAccount token without exposing the `default` ServiceAccount.
- `runtime_class_name`: optional Kubernetes `runtimeClassName` (for example `kata-fc` or `gvisor`).
- `image_pull_secrets`: up to 16 pull Secret names.
- `ephemeral_storage_mib`: optional ephemeral storage request and limit in MiB (`64..=1048576`).

## Libvirt

Libvirt supports two mutually exclusive boot modes: `disk_blob` (cloud-init raw disk) and `image` (direct-kernel-boot OCI rootfs).

### Disk blob mode (cloud-init)

```json
{
  "kind": "libvirt",
  "connection": "qemu:///session",
  "directory": "/var/lib/gatehouse/guests",
  "network": "workers",
  "disk_blob": "registry.example/vm-disks@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "memory_mib": 4096,
  "vcpus": 2
}
```

Publish the bootable **raw disk** as an OCI blob. Use that blob's digest in the template. The gateway runs ORAS and converts the raw bytes to a private QCOW2 disk with `qemu-img`. The gateway boots a transient KVM domain with a `cloud-localds` NoCloud seed. The image needs a BIOS-capable bootloader, cloud-init, systemd, `/usr/bin/gatehouse` and a `gatehouse` user and group.

### OCI direct-boot mode

```json
{
  "kind": "libvirt",
  "connection": "qemu:///system",
  "directory": "/var/lib/gatehouse/guests-oci",
  "network": "workers",
  "nwfilter": "clean-traffic",
  "image": "registry.example/worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "kernel_path": "/var/lib/gatehouse/kernels/vmlinux",
  "kernel_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "initrd_path": "/var/lib/gatehouse/kernels/initrd.img",
  "kernel_cmdline": "console=ttyS0 root=/dev/vda rw ip=dhcp init=/gatehouse-worker-init",
  "disk_mib": 8192,
  "memory_mib": 4096,
  "vcpus": 2
}
```

In OCI mode, the gateway fetches the digest-pinned OCI image via ORAS, unpacks it with bounded symlink-safe extraction, injects `/gatehouse-worker-init` and bootstrap files under `/var/lib/mochiba/bootstrap`, formats an ext4 rootfs (`disk_mib` defaults to 8192 MiB, range `256..=65536`), and converts it to a private QCOW2 disk. Optional `nwfilter` attaches a libvirt network filter to the guest interface.

Give the libvirt process and the gateway appropriate access to the dedicated `directory`. Allowed connection URIs are `qemu:///session`, `qemu:///system`, `qemu+unix:///session`, and `qemu+unix:///system`.

## Firecracker

The native `firecracker` backend boots one KVM microVM per lease with optional `jailer` chroot isolation, host TAP networking (`bridge` and/or static IPv4 allocation), and either a digest-pinned OCI container image (`image`) or a host BYO ext4 image (`rootfs_image_path`).

```json
{
  "kind": "firecracker",
  "firecracker_bin": "/usr/bin/firecracker",
  "state_dir": "/var/lib/gatehouse/firecracker",
  "jailer": {
    "bin": "/usr/bin/jailer",
    "uid": 10001,
    "gid": 10001
  },
  "kernel_image_path": "/var/lib/gatehouse/kernels/vmlinux",
  "kernel_image_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "image": "registry.example/worker@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "rootfs_size_mib": 4096,
  "vcpus": 2,
  "memory_mib": 2048,
  "network": {
    "tap_prefix": "mfc",
    "bridge": "br-workers",
    "static_ipv4": {
      "subnet_cidr": "172.30.0.0/24",
      "gateway_ip": "172.30.0.1",
      "dns_servers": ["1.1.1.1"]
    }
  }
}
```

- **OCI mode** (`image`, optional `rootfs_size_mib` in `256..=65536`, default 4096): unpacks the digest-pinned OCI image into a private ext4 rootfs with `/gatehouse-worker-init` and bootstrap material, and appends `init=/gatehouse-worker-init` to `boot_args`.
- **BYO rootfs mode** (`rootfs_image_path`, optional `rootfs_image_sha256`): verifies and copies the host ext4 drive, builds a read-only `seed` ext4 drive with bootstrap files, and appends `mochiba.seed=1` to `boot_args`.
- **Networking**: requires at least one of `network.bridge` or `network.static_ipv4`. Static IPv4 allocates collision-free guest addresses under a host flock and passes kernel `ip=` parameters.
- **Jailer**: refuses `uid = 0` or `gid = 0` unless `allow_root = true`. Lease metadata is stored outside the chroot under `<state_dir>/leases/`.
- Optional tool path overrides: `ip_helper_bin`, `oras_bin`, `mkfs_ext4_bin`.

## Firemage

The Firemage adapter creates a jailed Job with one private disk per lease. It checks the API identity, the network policy and the upstream routes before writing enrollment material. Use the UUIDs of resources owned by a dedicated Firemage account. Firemage currently requires its administrator permission to define, start and delete VMs. Mount the account token into the Gatehouse server. The guest orchestrator only receives its single-use enrollment token, CA, and configuration. [Firemage VM API](https://github.com/3lpsy/firemage/blob/main/crates/server/src/resources/vms.rs)

```json
{
  "kind": "firemage",
  "api": "https://compute.example",
  "owner_id": "01900000-0000-7000-8000-000000000010",
  "token_file": "/run/secrets/firemage-token",
  "ca_file": "/etc/gatehouse/compute-ca.pem",
  "kernel": "linux",
  "image": "registry.example/worker@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "vcpus": 2,
  "memory_mib": 4096,
  "disk_mib": 8192,
  "network_id": "01900000-0000-7000-8000-000000000011",
  "egress_policy_id": "01900000-0000-7000-8000-000000000012",
  "upstream_proxy_id": "01900000-0000-7000-8000-000000000013"
}
```

Firemage supports three mutually exclusive rootfs modes (plus optional `boot_args` up to 4096 bytes):
- **OCI image**: `image` (digest-pinned) + `disk_mib` (`256..=65536`).
- **Remote rootfs**: `rootfs_remote` with `{"url": "https://...", "sha256": "<64-hex>"}`.
- **Local rootfs**: `rootfs_local_path` (clean absolute path on the Firemage host).

Create a `firemage-only` network and attach a catalog egress policy. Configure a TCP tunnel named `mochiba-control` targeting the exact DNS name and port of the template catalog's HTTPS gateway endpoint. Choose a guest listener port such as 18443. The guest resolves the gateway's original TLS name to the Firemage listener. Enrollment and later mutually authenticated gRPC sessions pass through the tunnel. [Firemage networking](https://github.com/3lpsy/firemage/blob/main/docs/NETWORKS.md)

For the control tunnel and each permitted HTTP, SOCKS or additional TCP destination, select the configured upstream proxy UUID as the connection route. The root image pull uses that proxy with server DNS. Authorize registry and harness destinations there. Reserve the `mochiba-<compute-uuid>` names in the API account for worker definitions and their seed secrets. Release removes the VM first, then its secrets. [Firemage egress policies](https://github.com/3lpsy/firemage/blob/main/docs/EGRESS.md)

The managed OCI guest image needs a POSIX shell, `setpriv`, `gatehouse` and the chosen harness executable in PATH. The bootstrap drops privileges to UID/GID 10001. Set `[orchestrator].backend = "firemage"`, `max_sessions = 1`, and writable state, home and workspace paths below `/var/lib/mochiba-worker` in the orchestrator TOML. Set the profile execution target to **Firemage microVM** and grant its users the **firemage** target. Runtime capacity appears after the authenticated heartbeat. [Firemage managed boot sequence](https://github.com/3lpsy/firemage/blob/main/docs/USERDATA.md)

A registered Firemage guest can run the same runtime without an on-demand template. Enroll an orchestrator with the same guest network, supervisor and unprivileged account. Processes in one VM share the guest identity. A session-bound on-demand lease gives each session its own VM.

## SSH

The `ssh` backend (`mochiba-deployer-ssh`) provisions ephemeral orchestrator daemons on remote Linux or macOS hosts over OpenSSH without placing Vault provider or Git credentials on the remote machine.

```json
{
  "kind": "ssh",
  "host": "worker-1.example.internal",
  "port": 22,
  "username": "mochiba",
  "identity_file": "/etc/gatehouse/ssh/worker_id_ed25519",
  "known_hosts_file": "/etc/gatehouse/ssh/known_hosts",
  "remote_base_dir": "/var/lib/mochiba-ssh",
  "remote_gatehouse_bin": "/usr/local/bin/gatehouse",
  "connect_timeout_secs": 15,
  "use_systemd_run": true
}
```

Required fields:
- `host`: validated IPv4/IPv6 address (no zone IDs) or RFC 1123 hostname.
- `username`: POSIX login name (`1..=32` bytes, `[A-Za-z_][A-Za-z0-9_.-]*`).
- `identity_file`: clean absolute local path to a regular non-symlink private key file verified via `mochiba-private-files` with exact mode `0600` and size `1..=65536` bytes.
- `known_hosts_file`: mandatory clean absolute local path to a regular non-symlink `known_hosts` file owned by root or the server user and not group/world-writable (`1..=1048576` bytes).
- `remote_base_dir`: clean remote POSIX absolute path with at least two path components (for example `/var/lib/mochiba-ssh`; `/` and single-segment roots such as `/tmp` or `/var` are rejected).
- `remote_gatehouse_bin`: clean remote POSIX absolute path to the pre-installed `gatehouse` executable.

Optional fields:
- `port`: SSH TCP port (`1..=65535`, default `22`).
- `ssh_bin`: clean absolute local path to the OpenSSH client binary (defaults to `ssh` in `PATH`).
- `connect_timeout_secs`: OpenSSH `ConnectTimeout` in seconds (`1..=120`, default `15`).
- `use_systemd_run`: defaults to `false`. When `true` and `systemd-run` is available on a Linux host, launches the daemon as a transient user unit (`systemd-run --user --unit=mochiba-<uuid> --collect -p UMask=0077 --working-directory="$LEASE_DIR"`).

Security model and lifecycle:
- **Hardened OpenSSH invocation**: runs with `-F /dev/null`, `-T`, `BatchMode=yes`, `StrictHostKeyChecking=yes`, pinned `UserKnownHostsFile`, `GlobalKnownHostsFile=/dev/null`, `IdentitiesOnly=yes`, all forwarding and `ControlMaster` disabled, and stripped `SSH_AUTH_SOCK`, `SSH_AGENT_PID`, `SSH_ASKPASS`, and `DISPLAY` environment variables. All config and file checks run both at catalog load and before each SSH command.
- **Stdin-only bootstrap transfer**: packs `ca.pem`, `worker.toml`, `endpoint`, and `token` as `0600` entries in an in-memory pre-allocated `Zeroizing` POSIX ustar tar archive streamed exclusively over SSH stdin into `0700` `<remote_base_dir>/mochiba-<uuid>/bootstrap`. Enrollment runs with `--timeout-seconds 90` (strictly below the 120s provision timeout), and the single-use enrollment token is unlinked immediately after `gatehouse orchestrator enroll` and on exit or `HUP`/`INT`/`TERM` signals via POSIX traps.
- **Zero-secret Tier 2 egress**: JIT template validation rejects `egress_credential_injection` and `is_tls_interception_enabled`, keeping remote hosts under Tier 2 `EgressPlacement::Gatehouse` / `Auto` with zero Vault credentials on disk or in memory.
- **Isolated lease root and detached fallback**: `provision` writes `lease.id` immediately after creating `$LEASE_DIR` and executes `cd "$LEASE_DIR"` before `enroll` and detached launch so omitted `data_dir` and `allowed_workspace_roots` remain under `<remote_base_dir>/mochiba-<uuid>` rather than the SSH user's login `$HOME`. When `use_systemd_run` is `false` or unavailable (including macOS hosts), the daemon launches detached via `setsid` (`detached-pgrp`) or `nohup` (`detached`) with `</dev/null`, recording `daemon.mode`, `daemon.pid`, and monotonic start time (`daemon.start` from Linux `/proc/$PID/stat` field 22, falling back to `LC_ALL=C TZ=UTC ps -o lstart=`).
- **Ownership-verified teardown and orphan reconciliation**: `destroy` refuses symlinks (including `lease.id`), requires a matching `lease.id` before recursive removal or unit teardown (falling back only to `rmdir` for an empty untagged directory), scopes `systemd-user` units strictly to `WorkingDirectory == "$LEASE_DIR"` and fails closed on D-Bus errors or stuck `ActiveState` after `KILL`, verifies detached PIDs with full-width `ps -ww -o args=` and monotonic `daemon.start` before signaling the process group (`-$PID` when `PGID == PID`) with a 12s `SIGTERM` grace period and verified `SIGKILL` exit polling, and removes only `<remote_base_dir>/mochiba-<uuid>`. `list_managed` enumerates only `lease.id`-tagged directories and `WorkingDirectory`-matching user units for startup and periodic orphan sweeping.

## External bridge

The `external` backend (`mochiba-deployer-external`) delegates provisioning, teardown, and orphan enumeration to an operator-managed HTTPS/mTLS service implementing a 3-endpoint v1 JSON contract (`POST /v1/workers`, `DELETE /v1/workers/{lease_id}`, and `GET /v1/workers`).

```json
{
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
    "template_vmid": 9000
  }
}
```

- Enforces HTTPS with a pinned CA bundle (`ca_file`), optional mTLS (`client_cert_file` and `client_key_file`), request-time bearer token rotation (`token_file`), no redirects, and no environment proxy inheritance.
- Optional `display_provider` (1..=32 trimmed ASCII characters) labels the template as `External (<provider>)` in the API and WebUI.
- Set `[orchestrator].placement` explicitly in `worker_config_file` if you want placement shown for an external template.
- See [External HTTP/mTLS Provisioner Bridge](EXTERNAL-DEPLOYER.md) for the full wire contract, status mappings, security checklist, and reference adapter guides for GCP, Azure, Proxmox VE, and Hetzner Cloud.

## AWS EC2

The native `aws_ec2` provisioner launches and terminates ephemeral EC2 instances directly over the AWS EC2 Query API (`Version=2016-11-15`) signed with `AWS4-HMAC-SHA256`, with no AWS CLI or SDK dependency.

```json
{
  "kind": "aws_ec2",
  "region": "us-east-1",
  "owner_id": "gatehouse-prod",
  "credentials_file": "/run/secrets/aws-ec2-creds.json",
  "ami_id": "ami-0123456789abcdef0",
  "instance_type": "t3.small",
  "allowed_instance_types": ["t3.small", "c7g.medium"],
  "subnet_id": "subnet-0123456789abcdef0",
  "security_group_ids": ["sg-0123456789abcdef0"],
  "root_volume_gib": 24,
  "root_device_name": "/dev/xvda",
  "max_hourly_guard": 20,
  "max_lifetime_seconds": 14400,
  "extra_tags": {
    "env": "workers",
    "team": "platform"
  }
}
```

Required scoping and optional fields:
- `owner_id`: unique per-deployment identifier (1 to 64 ASCII alphanumeric, `-`, `_`, or `.` characters) stamped into `mochiba:owner` and combined with `subnet_id` on every `DescribeInstances` query and client-side check so multiple Gatehouse servers sharing an AWS account and region never discover or terminate each other's instances.
- `root_device_name`: defaults to `/dev/xvda` (Amazon Linux). Always set this to match the AMI's actual `RootDeviceName` (for example `/dev/sda1` on Debian, Ubuntu, and RHEL AMIs); otherwise EC2 attaches a second empty `gp3` volume at `/dev/xvda` while leaving the actual root disk with the AMI's default size, encryption, and `DeleteOnTermination` settings.
- `endpoint`: HTTPS root URL override (defaults to `https://ec2.<region>.amazonaws.com/`). Non-HTTPS schemes, credentials, non-root paths, queries, and fragments are rejected.
- `ca_file`: absolute PEM CA bundle path (regular file opened non-blocking). When set, built-in WebPKI roots are disabled and only certificates in `ca_file` are trusted.
- `iam_instance_profile`: instance profile name or ARN. Omit unless the workload strictly requires one, and never attach EC2 management permissions (`ec2:RunInstances`, `ec2:TerminateInstances`, `ec2:CreateTags`) to a worker instance profile.
- `key_name`: optional EC2 SSH key pair name for break-glass host access.

### Credentials file and STS rotation

`credentials_file` must be an absolute path to a regular, single-link, owner-only (`0600`) file owned by the Gatehouse process UID (symlinks are refused). Gatehouse re-reads the file on every EC2 request, allowing external STS, Vault, or cron writers to atomically rotate temporary credentials without restarting Gatehouse.

Supported formats:
- JSON (`snake_case` or AWS `PascalCase`): `access_key_id` / `AccessKeyId`, `secret_access_key` / `SecretAccessKey`, and optional `session_token` / `SessionToken`.
- Environment file: `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, and optional `AWS_SESSION_TOKEN` (comments, `export `, matching quotes, and lowercase aliases are accepted).

### AMI prerequisites

The AMI must include `cloud-init`, `systemd`, `/usr/bin/gatehouse`, a `gatehouse` user and group, and the configured session runtime/harnesses. The `worker_config_file` must keep Tier 1 egress secret injection disabled (`egress_credential_injection = false`, `is_tls_interception_enabled = false`) and route session traffic through Gatehouse (`EgressPlacement::Gatehouse`) so zero Vault, SSH, or provider secrets ever exist on the EC2 instance.

`UserData` delivers the single-use enrollment token (bound to the first CSR and expiring after 600s). Do not grant `ec2:DescribeInstanceAttribute` to untrusted IAM principals. Because `MetadataOptions.HttpEndpoint=enabled` with `HttpTokens=required` and `HttpPutResponseHopLimit=1` blocks containerized sessions from reaching IMDS while `local` or host-networked sessions share host-namespace visibility to `169.254.169.254/latest/user-data`, prefer containerized session runtimes (`docker` or `podman`) and omit `iam_instance_profile` unless strictly needed.

### Cost and isolation guardrails

- **Deployment and subnet scoping**: every launch stamps `mochiba:owner=<owner_id>`, `mochiba:managed-by=gatehouse`, `mochiba:lease=<lease-id>`, and `Name=mochiba-<lease-id>` (plus up to 46 `extra_tags` within AWS's 50-tag limit). Both `destroy` and `list_managed` filter on `mochiba:managed-by`, `mochiba:owner`, and `subnet-id`, and independently verify all four tags, subnet membership, and canonical `i-` instance ID syntax client-side before taking action.
- **Instance-type allowlist**: `allowed_instance_types` is mandatory (1 to 64 entries) and must contain `instance_type`.
- **Hourly launch cap**: `max_hourly_guard` caps rolling 1-hour `RunInstances` launches (default `20`, range `1..=500`); idempotent retries for the same lease ID do not double-count.
- **Bounded lease lifetime**: `max_lifetime_seconds` (default `14400`, range `60..=86400`) ceilings the template's `lifetime_seconds`.
- **Idempotency and cleanup**: launches pass `ClientToken=<lease-id>`, `InstanceInitiatedShutdownBehavior=terminate`, IMDSv2 (`HttpEndpoint=enabled`, `HttpTokens=required`, `HttpPutResponseHopLimit=1`), and an encrypted `gp3` root volume (`8..=512` GiB, `DeleteOnTermination=true`).
- **Ownership-verified termination and orphan sweep**: `destroy` keeps the lease slot charged until all matching instances reach `terminated` or disappear, and both `destroy` and `list_managed` fail closed on repeated pagination tokens or truncation past 50 pages.

### Minimal least-privilege IAM policy

Replace `<region>`, `<account>`, `<owner-id>`, `<ami-id>`, `<subnet-id>`, and `<sg-id>` with your deployment values:

```json
{
  "Version": "2012-10-17",
  "Statement": [
    {
      "Sid": "RunTaggedGatehouseInstances",
      "Effect": "Allow",
      "Action": "ec2:RunInstances",
      "Resource": "arn:aws:ec2:<region>:<account>:instance/*",
      "Condition": {
        "StringEquals": {
          "aws:RequestTag/mochiba:managed-by": "gatehouse",
          "aws:RequestTag/mochiba:owner": "<owner-id>"
        },
        "StringLike": {
          "aws:RequestTag/mochiba:lease": "*"
        }
      }
    },
    {
      "Sid": "RunInstancesSupportingResources",
      "Effect": "Allow",
      "Action": "ec2:RunInstances",
      "Resource": [
        "arn:aws:ec2:<region>::image/<ami-id>",
        "arn:aws:ec2:<region>:<account>:subnet/<subnet-id>",
        "arn:aws:ec2:<region>:<account>:security-group/<sg-id>",
        "arn:aws:ec2:<region>:<account>:volume/*",
        "arn:aws:ec2:<region>:<account>:network-interface/*"
      ]
    },
    {
      "Sid": "TagInstancesOnLaunch",
      "Effect": "Allow",
      "Action": "ec2:CreateTags",
      "Resource": "arn:aws:ec2:<region>:<account>:instance/*",
      "Condition": {
        "StringEquals": {
          "ec2:CreateAction": "RunInstances",
          "aws:RequestTag/mochiba:managed-by": "gatehouse",
          "aws:RequestTag/mochiba:owner": "<owner-id>"
        }
      }
    },
    {
      "Sid": "TerminateGatehouseInstances",
      "Effect": "Allow",
      "Action": "ec2:TerminateInstances",
      "Resource": "arn:aws:ec2:<region>:<account>:instance/*",
      "Condition": {
        "StringEquals": {
          "ec2:ResourceTag/mochiba:managed-by": "gatehouse",
          "ec2:ResourceTag/mochiba:owner": "<owner-id>"
        }
      }
    },
    {
      "Sid": "DescribeInstancesForReconcile",
      "Effect": "Allow",
      "Action": "ec2:DescribeInstances",
      "Resource": "*"
    }
  ]
}
```

## boat.dev

The `boat` adapter (`mochiba-deployer-boat`) provisions one ephemeral cloud `boat.dev` microVM sandbox per lease over HTTPS, executes a POSIX `/bin/sh` bootstrap using a pre-installed `gatehouse` binary, and launches the orchestrator daemon detached.

```json
{
  "kind": "boat",
  "api": "https://boat.dev/api/v1",
  "token_file": "/run/secrets/boat-token",
  "ca_file": "/etc/gatehouse/boat-ca.pem",
  "org": "acme-org",
  "ttl_seconds": 3600,
  "ready_timeout_secs": 90,
  "gatehouse_bin": "/usr/local/bin/gatehouse",
  "type": "default",
  "snapshot": "mochiba-worker-v1"
}
```

- **Private API token and zero-restart rotation**: `token_file` must be an owner-only regular file (`0600`, single link, matching the server UID). Gatehouse reads `token_file` on each API request so operators can rotate credentials on disk without restarting the server. Optional `ca_file` pins TLS exclusively to the provided PEM bundle with built-in roots disabled, and HTTP redirects are always refused.
- **Pre-installed `gatehouse_bin` (no remote install scripts)**: The target sandbox image or `snapshot` must bake the `gatehouse` executable at `gatehouse_bin` (default `/usr/local/bin/gatehouse`) along with any enabled harness binaries and a POSIX `/bin/sh` plus `base64`. Bootstrap fails loudly if `gatehouse_bin` is not executable and never downloads install scripts from the network.
- **Bounded TTL and immediate rollback**: `ttl_seconds` (`60..=86400`) defaults to the template's `lifetime_seconds` and cannot exceed `lifetime_seconds`, ensuring `boat.dev` auto-reaps sandboxes on or before lease expiry. If readiness polling (`ready_timeout_secs`, `10..=300`, default `90`), enrollment, or detached daemon startup fails, Gatehouse immediately executes a bounded `stop` + `DELETE` rollback.
- **Idempotent cleanup and paginated orphan reconciliation**: `destroy` verifies `mochiba.managed-by` / `mochiba.compute-id` labels, stops and deletes the sandbox, and confirms removal via `GET /sandboxes/{id}` so the lease slot stays charged until the sandbox is gone. `list_managed` paginates `GET /sandboxes` to reconcile leaked sandboxes.
- **Zero-secret Tier 2 egress**: Like all JIT templates, `boat` templates reject Tier 1 `egress_credential_injection` and `is_tls_interception_enabled`. Outbound HTTP/HTTPS/WebSocket/SOCKS5 traffic, Git SSH signing, and `TunnelRoute::Gatehouse` routes tunnel over the worker's mTLS channel so Vault secrets and SSH private keys never enter the sandbox.

## API

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/api/v1/worker-templates` | Templates usable with the caller's granted profiles and execution targets, including `backend`, optional `display_provider`, `runtime_backend`, `placement`, `description`, `source` (`static` or `stored`) and `read_only` |
| PUT | `/api/v1/worker-leases/{uuidv7}` | Reserve with `{"template_id":"development"}`. Optional `session_id` must equal the lease ID and scopes the worker to that session. Retry using the same ID. |
| GET | `/api/v1/worker-leases/{id}` | Current state and machine ID for the owner or administrator |
| GET | `/api/v1/worker-leases?after=cursor` | Page through active leases. Administrators see all owners. |
| DELETE | `/api/v1/worker-leases/{id}` | Revoke access and request cleanup. Repeat to read the current state. |

## Stored templates

An administrator can add templates through the API without editing the file. A stored template
borrows the provisioner backend of a file template (its base) and sets its own profile, capacity,
lifetime, description and orchestrator configuration. The backend is never written through the
API: backend fields name host files (`token_file`, `identity_file`, `registry_auth_file`),
binaries and provider credentials on the Gatehouse host, so they stay in the operator's file,
like secret providers. Stored templates need a templates file for the `endpoint`, the
`server_ca_file` and at least one base; `"templates": []` alone gives none to build on.

A template starts orchestrators that run code on compute the server controls, so every route
below is administrator-only. File templates are read-only through the API: `PUT` and `DELETE`
on their ids answer 403, and a stored template can never take a file template's id.

The value, all keys required unless noted, unknown keys rejected:

| Key | Meaning |
| --- | --- |
| `id` | Letters, digits, `_`, `-`; starts alphanumeric; at most 60 bytes. Must equal the path id. |
| `base_template_id` | A file template's id. Fixed after creation: change it under a new `id`. |
| `profile_id` | The profile workers enroll under (UUIDv7). |
| `capacity` | Concurrent leases, `1..=64`. |
| `lifetime_seconds` | `60..=86400`, and at most the base's `lifetime_seconds`. |
| `worker_config` | The orchestrator TOML a file template names with `worker_config_file`, at most 64 KiB. Tier 1 `egress_credential_injection` and TLS interception are rejected. It is not a secret and is returned as stored. |
| `description` | Optional, at most 160 bytes after trimming, no control characters. |

The validation is the file loader's. The record that `GET` and `PUT` return:

```json
{
  "revision": 3,
  "value": { "id": "small", "base_template_id": "development", "profile_id": "01900000-0000-7000-8000-000000000001",
             "capacity": 2, "lifetime_seconds": 3600, "worker_config": "[orchestrator]\nbackend = \"local\"\n" },
  "source": "stored",
  "read_only": false,
  "is_base_available": true,
  "summary": { "id": "small", "profile_id": "01900000-0000-7000-8000-000000000001", "backend": "kubernetes",
               "capacity": 2, "lifetime_seconds": 3600, "runtime_backend": "local", "placement": "kubernetes_pod" }
}
```

`summary` is computed by the server: `backend` and `display_provider` come from the base,
`runtime_backend` and `placement` from `worker_config`. For a file template `revision` and
`value` are `null`, `source` is `static` and `read_only` is `true`.

A stored template can outlive what it was built on. When its base leaves the file,
`is_base_available` is `false`. When the base remains but no longer admits the value, for
example because its `lifetime_seconds` fell below the template's, `is_base_available` stays
`true`. In both cases `summary` is `null`, the template cannot be leased, and `GET` and `DELETE`
at its revision still work. Writing a value the base admits makes it usable again.

| Method | Path | Body | Success | Errors |
| --- | --- | --- | --- | --- |
| GET | `/api/v1/worker-templates/{id}` | none | 200 and the record | 403 not an administrator, 404 absent or deleted |
| PUT | `/api/v1/worker-templates/{id}` | `{"expected_revision": null or N, "value": {...}}` | 200 and the stored record | 400 invalid value, path and `id` differ, or unknown base; 403 not an administrator or a file template's id; 409 `null` while it exists, `N` not the current revision, or a changed `base_template_id` |
| DELETE | `/api/v1/worker-templates/{id}?expected_revision=N` | none | 204 | 403 not an administrator or a file template; 404 absent or deleted; 409 `N` not the current revision, or the template is referenced |

A template is referenced while a lease that names it still holds a slot (until its compute is
destroyed) or while a workflow that is not archived targets it. A profile's
`agent_tools.allowed_worker_templates` is an allow-list: it does not block a delete, and an entry
may name a template created later. Create with `null` also re-creates a deleted
id. Writes are logged with the template id and the acting administrator.

If a base disappears from the file, stored templates built on it stop being listed and cannot be
leased, though `GET` by id still answers them; their existing leases cannot be cleaned up until the base returns, as with a removed file
template.

The gateway persists the slot, lease and one-use enrollment token hash in one transaction. The compute name comes from a separate gateway-generated UUID. A failed provider call keeps its slot until cleanup confirms the resource is gone. After an interrupted create, the controller waits out the bounded provision attempt before removing resources. On restart and periodically thereafter, the controller reconciles leases from the database and sweeps unreferenced managed compute orphans older than the 60-second grace window.

[Kubernetes Pod API](https://kubernetes.io/docs/reference/kubernetes-api/core/pod-v1/) · [libvirt domain XML](https://libvirt.org/formatdomain.html) · [cloud-init NoCloud](https://docs.cloud-init.io/en/latest/reference/datasources/nocloud.html) · [ORAS blob fetch](https://oras.land/docs/commands/oras_blob_fetch/) · [QEMU disk conversion](https://www.qemu.org/docs/master/tools/qemu-img.html)
