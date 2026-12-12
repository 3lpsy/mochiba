# Orchestrator configuration

Resolution is deterministic: CLI overrides environment, environment overrides
TOML, TOML overrides defaults. Unknown TOML keys and invalid values fail startup.
Relative TOML paths resolve from the configuration file; relative CLI and
environment paths resolve from the current directory.

`--config` and `GATEHOUSE_ORCH_CONFIG` select the TOML file and therefore have
no TOML equivalent. Every runtime setting has all three forms:

| TOML | CLI | Environment |
|---|---|---|
| `orchestrator.data_dir` | `--data-dir` | `GATEHOUSE_ORCH_DATA_DIR` |
| `orchestrator.session_home_root` | `--session-home-root` | `GATEHOUSE_ORCH_SESSION_HOME_ROOT` |
| `orchestrator.backend` | `--backend` | `GATEHOUSE_ORCH_BACKEND` |
| `orchestrator.placement` | `--placement` | `GATEHOUSE_ORCH_PLACEMENT` |
| `orchestrator.allowed_workspace_roots` | `--allowed-workspace-root` | `GATEHOUSE_ORCH_ALLOWED_WORKSPACE_ROOTS` |
| `orchestrator.max_sessions` | `--max-sessions` | `GATEHOUSE_ORCH_MAX_SESSIONS` |
| `orchestrator.shutdown_grace_ms` | `--shutdown-grace-ms` | `GATEHOUSE_ORCH_SHUTDOWN_GRACE_MS` |
| `orchestrator.workspace_git_origins` | `--workspace-git-origin` | `GATEHOUSE_ORCH_WORKSPACE_GIT_ORIGINS` |
| `local.current_identity` | `--local-current-identity[=BOOL]` | `GATEHOUSE_ORCH_LOCAL_CURRENT_IDENTITY` |
| `local.allow_root` | `--local-allow-root[=BOOL]` | `GATEHOUSE_ORCH_LOCAL_ALLOW_ROOT` |
| `local.allowed_uids` | `--local-allowed-uid` | `GATEHOUSE_ORCH_LOCAL_ALLOWED_UIDS` |
| `local.allowed_gids` | `--local-allowed-gid` | `GATEHOUSE_ORCH_LOCAL_ALLOWED_GIDS` |
| `docker.identity_mapping` | `--docker-identity-mapping` | `GATEHOUSE_ORCH_DOCKER_IDENTITY_MAPPING` |
| `docker.executable` | `--docker-executable` | `GATEHOUSE_ORCH_DOCKER_EXECUTABLE` |
| `docker.default_image` | `--docker-default-image` | `GATEHOUSE_ORCH_DOCKER_DEFAULT_IMAGE` |
| `docker.network` | `--docker-network` | `GATEHOUSE_ORCH_DOCKER_NETWORK` |
| `docker.network_isolation_enabled` | - | `GATEHOUSE_ORCH_DOCKER_NETWORK_ISOLATION_ENABLED` |
| `docker.firewall_engine` | - | `GATEHOUSE_ORCH_DOCKER_FIREWALL_ENGINE` |
| `docker.firewall_bin` | - | `GATEHOUSE_ORCH_DOCKER_FIREWALL_BIN` |
| `docker.memory_bytes` | `--docker-memory-bytes` | `GATEHOUSE_ORCH_DOCKER_MEMORY_BYTES` |
| `docker.cpu_cores` | `--docker-cpu-cores` | `GATEHOUSE_ORCH_DOCKER_CPU_CORES` |
| `docker.pids` | `--docker-pids` | `GATEHOUSE_ORCH_DOCKER_PIDS` |
| `docker.tmpfs_bytes` | `--docker-tmpfs-bytes` | `GATEHOUSE_ORCH_DOCKER_TMPFS_BYTES` |
| `docker.uid` | `--docker-uid` | `GATEHOUSE_ORCH_DOCKER_UID` |
| `docker.gid` | `--docker-gid` | `GATEHOUSE_ORCH_DOCKER_GID` |
| `docker.allow_root` | `--docker-allow-root[=BOOL]` | `GATEHOUSE_ORCH_DOCKER_ALLOW_ROOT` |
| `podman.identity_mapping` | `--podman-identity-mapping` | `GATEHOUSE_ORCH_PODMAN_IDENTITY_MAPPING` |
| `podman.executable` | `--podman-executable` | `GATEHOUSE_ORCH_PODMAN_EXECUTABLE` |
| `podman.default_image` | `--podman-default-image` | `GATEHOUSE_ORCH_PODMAN_DEFAULT_IMAGE` |
| `podman.network` | `--podman-network` | `GATEHOUSE_ORCH_PODMAN_NETWORK` |
| `podman.network_isolation_enabled` | - | `GATEHOUSE_ORCH_PODMAN_NETWORK_ISOLATION_ENABLED` |
| `podman.firewall_engine` | - | `GATEHOUSE_ORCH_PODMAN_FIREWALL_ENGINE` |
| `podman.firewall_bin` | - | `GATEHOUSE_ORCH_PODMAN_FIREWALL_BIN` |
| `podman.memory_bytes` | `--podman-memory-bytes` | `GATEHOUSE_ORCH_PODMAN_MEMORY_BYTES` |
| `podman.cpu_cores` | `--podman-cpu-cores` | `GATEHOUSE_ORCH_PODMAN_CPU_CORES` |
| `podman.pids` | `--podman-pids` | `GATEHOUSE_ORCH_PODMAN_PIDS` |
| `podman.tmpfs_bytes` | `--podman-tmpfs-bytes` | `GATEHOUSE_ORCH_PODMAN_TMPFS_BYTES` |
| `podman.uid` | `--podman-uid` | `GATEHOUSE_ORCH_PODMAN_UID` |
| `podman.gid` | `--podman-gid` | `GATEHOUSE_ORCH_PODMAN_GID` |
| `podman.allow_root` | `--podman-allow-root[=BOOL]` | `GATEHOUSE_ORCH_PODMAN_ALLOW_ROOT` |
| `kubernetes.*` | `--kubernetes-*` | `GATEHOUSE_ORCH_KUBERNETES_*` |
| `libvirt.*` | `--libvirt-*` | `GATEHOUSE_ORCH_LIBVIRT_*` |
| `firecracker.*` | `--firecracker-*` | `GATEHOUSE_ORCH_FIRECRACKER_*` |
| `bwrap.*` | `--bwrap-*` | `GATEHOUSE_ORCH_BWRAP_*` |
| `network.dns_servers` | - | `GATEHOUSE_ORCH_NETWORK_DNS_SERVERS` |
| `harness.antigravity.enabled` | `--antigravity-enabled[=BOOL]` | `GATEHOUSE_ORCH_ANTIGRAVITY_ENABLED` |
| `harness.antigravity.executable` | `--antigravity-executable` | `GATEHOUSE_ORCH_ANTIGRAVITY_EXECUTABLE` |
| `harness.antigravity.image` | `--antigravity-image` | `GATEHOUSE_ORCH_ANTIGRAVITY_IMAGE` |
| `harness.codex.enabled` | `--codex-enabled[=BOOL]` | `GATEHOUSE_ORCH_CODEX_ENABLED` |
| `harness.codex.executable` | `--codex-executable` | `GATEHOUSE_ORCH_CODEX_EXECUTABLE` |
| `harness.codex.image` | `--codex-image` | `GATEHOUSE_ORCH_CODEX_IMAGE` |
| `harness.claude.enabled` | `--claude-enabled[=BOOL]` | `GATEHOUSE_ORCH_CLAUDE_ENABLED` |
| `harness.claude.executable` | `--claude-executable` | `GATEHOUSE_ORCH_CLAUDE_EXECUTABLE` |
| `harness.claude.image` | `--claude-image` | `GATEHOUSE_ORCH_CLAUDE_IMAGE` |
| `harness.claude.max_line_bytes` | `--claude-max-line-bytes` | `GATEHOUSE_ORCH_CLAUDE_MAX_LINE_BYTES` |
| `harness.opencode.enabled` | `--opencode-enabled[=BOOL]` | `GATEHOUSE_ORCH_OPENCODE_ENABLED` |
| `harness.opencode.executable` | `--opencode-executable` | `GATEHOUSE_ORCH_OPENCODE_EXECUTABLE` |
| `harness.opencode.image` | `--opencode-image` | `GATEHOUSE_ORCH_OPENCODE_IMAGE` |
| `harness.opencode.startup_timeout_ms` | `--opencode-startup-timeout-ms` | `GATEHOUSE_ORCH_OPENCODE_STARTUP_TIMEOUT_MS` |
| `harness.opencode.request_timeout_ms` | `--opencode-request-timeout-ms` | `GATEHOUSE_ORCH_OPENCODE_REQUEST_TIMEOUT_MS` |
| `harness.opencode.container_port` | `--opencode-container-port` | `GATEHOUSE_ORCH_OPENCODE_CONTAINER_PORT` |
| `harness.opencode.max_sse_reconnects` | `--opencode-max-sse-reconnects` | `GATEHOUSE_ORCH_OPENCODE_MAX_SSE_RECONNECTS` |

Boolean flags without a value mean `true`; use `--flag=false` to turn one off.
UID/GID environment lists are comma-separated. A custom local identity requires
both its UID and every primary/supplementary GID to be allowlisted. Workspace
roots use the platform path separator. Backend values are `local`, `docker`,
`podman`, `firemage`, `kubernetes`, `libvirt`, `firecracker`, and `bwrap`. Optional
`orchestrator.placement` accepts `host`, `shared_container`, `kubernetes_pod`,
or `virtual_machine` to declare where the orchestrator itself runs separately
from its session runtime. Container and OCI images require a full `@sha256:`
digest. A harness-specific image overrides the selected backend's
`default_image`; backend sections are independent. See
[orchestrator.example.toml](../config/orchestrator.example.toml) for the full
`[kubernetes]`, `[libvirt]`, `[firecracker]`, and `[bwrap]` keys.

The rootless `bwrap` backend isolates each Linux session with unprivileged user,
PID, mount, IPC, UTS, and network namespaces (`--unshare-net`), allowlisted
read-only host OS roots, a bounded `/tmp` tmpfs, seccomp filtering,
`PR_SET_NO_NEW_PRIVS`, and `memfd` secret delivery (`--args <fd>`). Policy
networking requires a loopback `network.bind_address` (`127.0.0.1` or `::1`)
and supports either the default zero-NIC UDS egress bridge (`bwrap-net-bridge`,
including reverse inbound UDS forwarding for OpenCode) or `pasta --splice-only`
(`bwrap.enable_pasta = true`). Optional `bwrap.max_memory_mib` and
`bwrap.max_pids` enforce `RLIMIT_AS` and per-UID `RLIMIT_NPROC` rather than
cgroup RSS limits.

Container `identity_mapping` currently accepts only `host`. The adapter verifies a
local rootful engine and rejects rootless, remote, and remapped identities before
launch. It also checks the created container's namespace mode. It does not override
engine user namespaces to bypass these checks. Rootless keep-id mapping is not yet
implemented.

## Standalone commands

`config` validates and prints a non-secret summary. `capabilities` prints the selected
backend's supported mechanisms without launching a harness. `probe <harness>` launches a
bounded version probe through the selected backend. `run <harness>` exercises
the full policy and session manager for one prompt, printing normalized event
envelopes as JSON Lines. It exits on the matching completed turn or terminal
status and always attempts cleanup. `--interactive` permits terminal responses
to provider approval and user-input requests; without it, attention fails closed.

Local sessions use the daemon identity unless `--uid` and `--gid` are supplied
together and allowed by policy. Container sessions use the selected backend's
`uid`/`gid`, with per-command overrides available for standalone testing. The daemon
must be able to assign the private session home to that identity. Workspace ownership
is unchanged, so deployments must supply suitable workspace and ancestor permissions.

`daemon` connects to Gatehouse through the outbound control stream using
`--endpoint`, `--orchestrator-id`, `--profile-id`, `--server-ca`,
`--client-certificate`, and `--client-key`. The endpoint requires HTTPS and a
provisioned machine identity. Keep this control trust separate from any future
harness interception CA. The command does not provision a Gatehouse server.

## Capabilities and policy

`run --require-capability <capability>` adds an explicit runtime requirement.
Names such as `process-execution`, `resource-limits`, and `tls-interception` are
parsed into typed constraints. The profile and backend check requirements before
launch; unsupported requirements fail instead of selecting a weaker target.

`run --network` accepts `unrestricted`, `disabled`, or `loopback`. The local backend
does not enforce network isolation and rejects restricted network requests. Container
backends reject unsupported combinations such as published ports with networking
disabled. Destination policies have typed revision references, but a request for an
unimplemented enforcing gateway fails. Proxy configuration alone is not enforcement.
DNS policies, TLS interception, service tunnels, PTYs, and durable process attachment
must not be inferred from a backend's name; inspect its reported capabilities.

## Credentials and assets

Standalone runs import only explicitly named credentials through repeated
`--credential-env NAME` arguments. Values come from the caller's environment;
never pass values as command arguments or put them in an asset manifest.

| Harness | Accepted credential names |
|---|---|
| Claude | `ANTHROPIC_API_KEY` |
| Codex | `OPENAI_API_KEY`, `CODEX_API_KEY` |
| Antigravity | `GEMINI_API_KEY` |
| OpenCode | `LITELLM_API_KEY`, `OPENCODE_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GOOGLE_GENERATIVE_AI_API_KEY`, `GROQ_API_KEY` |

Credential leases bind redemption to a session, actor, profile, harness, purpose,
and recipient. Native account login flows are separate from environment import.
Registry grants remain engine-only: Docker uses a temporary config directory and
Podman uses `pull --authfile`. Neither credential file enters a harness mount.

`run --asset-manifest FILE` reads a bounded JSON array of resolved assets with
validated targets and content hashes. Linux installation uses opened directory
handles, rejects links and mount crossings, and never overwrites existing content.
Publication is atomic when unnamed temporary files are supported; otherwise the
installer uses exclusive creation before launch and reports that limitation.
Nonempty asset installation on other host platforms is unsupported.

Workspace assets remain after stop because another workspace writer can replace
them concurrently. The orchestrator does not attempt an unsafe read/hash/unlink
sequence. Private session homes are removed after owned processes stop and cannot
be reused as new session homes.

## Filesystem access

`SessionManager::filesystem` provides typed capability discovery, stat, paginated
listing, bounded ranged reads, atomic creation and versioned overwrite where
supported. Requests carry an opaque root ID and relative path. Profiles and sessions
grant `BrowseFiles`, `CreateFiles` and `WriteFiles` separately; event observation does
not imply file access. An overwrite names the version it replaces and fails on a conflict.

The Linux adapter pins the workspace before launch and rejects overlap with
orchestrator storage. It rejects symlinks, mount crossings, special files, hardlinked
files, and known private configuration names. These path controls do not detect
credentials copied into ordinary workspace files, and they do not isolate the
harness process itself. Listing pages and active-file reads are not snapshots.

Rename, delete, watches, per-session transfer quotas, and filesystem UI
routes remain unimplemented. The adapter exposes neither host paths nor arbitrary
shell commands to callers.

## Testing

Unit and protocol tests use mocked providers. Native integration tests exercise
local processes and files without provider credentials. CI's `test-engines` gate runs the
Podman isolation round trip in a disposable Linux guest with a rootful engine, against an offline
fixture image and no provider key; the Docker case waits for a guest with Docker Engine.
Opt-in live qualification tests (`MOCHIBA_QUALIFY_POSTGRES_URL`, `MOCHIBA_QUALIFY_RUNTIMES`,
`MOCHIBA_QUALIFY_TEST_IMAGE`, `MOCHIBA_QUALIFY_REQUIRED=1`) verify PostgreSQL migrations/queries
and live runtime firewall/PTY/port-forward probes when an external environment is provisioned, and
skip cleanly in offline CI. See [CI](internal/CI.md).

## Isolation notes

- The workspace and every additional directory are canonicalized and checked
  against configured roots before launch.
- Approval behavior is intersected with the selected profile before a driver
  sees the request; profile builders allow only `untrusted` and `on_request`
  modes, plus one-shot approval or denial decisions, unless the composition
  root explicitly grants broader behavior.
- Session homes are private and managed assets never replace existing files.
- Docker and Podman harnesses are read-only outside explicit mounts and tmpfs, use resource
  limits, drop all capabilities, set `no-new-privileges`, publish only to host loopback,
  and support per-session isolated bridges with verified host `nftables`/`iptables` egress
  filtering (`NetworkIsolation`), guest PTYs, and staged Git workspaces. Rootless or remote
  Podman engines fail `NetworkIsolation` verification closed.
- Kubernetes session pods run non-root with a read-only root filesystem, dropped
  capabilities, `RuntimeDefault` seccomp, disabled ServiceAccount token automount,
  bounded resources, and UID-verified deletion. With `network_policy_enforcement = true`
  and passing RBAC probes, per-session `NetworkPolicy` resources enforce `Policy` and
  `Disabled` modes, created before the pod and removed only after the pod disappears.
  Kubernetes also supports `pods/exec` PTYs, `pods/portforward` loopback HTTP bridges,
  and bounded staged Git bundle Secrets (`workspace_secret_max_bytes`, default `768 KiB`).
- libvirt / QEMU sessions run in transient KVM domains from digest-pinned OCI images
  or private qcow2 disk overlays, with vCPU/memory/disk limits, optional per-session
  managed `nwfilter` (`NetworkIsolation`), virtio-serial guest PTYs and loopback port
  forwarding, and staged Git workspaces.
- Firecracker sessions run in direct or jailed microVMs from digest-pinned OCI images
  or cloned BYO rootfs drives, with a pinned kernel, vsock guest supervisor channel
  (including base64 PTYs and dedicated vsock port `5201` loopback forwarding), optional
  TAP networking with verified `nftables`/`iptables` isolation, `workspace.ext4` staged
  Git drives, and PID/start-time verified orphan cleanup.
- Bubblewrap (`bwrap`) sessions run in rootless Linux user, PID, IPC, UTS, mount, and
  optional network namespaces with allowlisted read-only host OS roots, bounded `/tmp`
  tmpfs, seccomp BPF filtering, `PR_SET_NO_NEW_PRIVS`, `memfd_create` secret delivery,
  opt-in `RLIMIT_AS`/`RLIMIT_NPROC` limits, hardened interactive PTYs, staged Git
  workspaces, UDS MCP/Git-SSH proxying, and `/proc/<pid>/stat` start-time + `pgrp`
  verified orphan reconciliation. In `Policy` mode, `bwrap` uses either a zero-NIC UDS
  egress bridge (read-only outbound socket directory plus symlink-safe inbound forwarding)
  or `pasta --splice-only` over loopback `network.bind_address`.
- OpenCode binds `127.0.0.1` inside Kubernetes pods, libvirt VMs, Firecracker microVMs,
  and Bubblewrap sandboxes, and is reached strictly over orchestrator `127.0.0.1:0`
  loopback forwarders (`pods/portforward`, virtio-serial mux, vsock port `5201`, or
  Bubblewrap reverse UDS / `pasta -t` forwarding). Docker and Podman publish the container
  port strictly to host loopback (`127.0.0.1`). Codex and Claude can run with networking
  disabled.
- The orchestrator container may receive an engine socket when needed. Harness
  launch validation rejects Docker, Podman, and containerd sockets as mounts.

The optional Antigravity harness runs the Google CLI over ACP. See [Antigravity setup](ANTIGRAVITY.md).
