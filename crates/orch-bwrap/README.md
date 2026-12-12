# mochiba-orch-bwrap

Rootless Linux `bubblewrap` (`bwrap`) and `pasta`/netns `ExecutionBackend` (`BackendKind::Bwrap`) for the Gatehouse orchestrator.

## Job

- Launch each session in isolated Linux user, PID, mount, IPC, UTS, and network namespaces without requiring root privileges or a container daemon.
- Expose only allowlisted read-only host system paths, a bounded `/tmp` tmpfs, and explicit session workspace/home mounts.
- Deliver secret environment variables through `memfd_create` (`--args <fd>`) with zeroization so secrets never appear in `/proc/<pid>/cmdline`.
- Enforce fail-closed network isolation (`--unshare-net`) for `Disabled`, `Loopback`, and verified `Policy` modes using either a zero-NIC Unix-socket egress bridge (`bwrap-net-bridge`, including reverse inbound forwarding for OpenCode) or `pasta --splice-only`.
- Spawn hardened interactive sandbox PTYs and reconcile orphaned `bwrap` and `pasta` processes using `/proc/<pid>/stat` start-time verification.

## Callers

- `mochiba-orch`: constructs and verifies `BwrapBackend` from `OrchestratorConfig`.
- `mochiba-gatehouse`: dispatches the internal `bwrap-net-bridge` helper subcommand to `run_bwrap_net_bridge`.
