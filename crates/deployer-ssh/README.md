# mochiba-deployer-ssh

SSH just-in-time (JIT) provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `SshDeployConfig`).

## Responsibilities

- Provisions ephemeral remote orchestrator daemons over hardened OpenSSH (`-F /dev/null`, `-T`, `BatchMode=yes`, `StrictHostKeyChecking=yes`, pinned `UserKnownHostsFile`, `GlobalKnownHostsFile=/dev/null`, `IdentitiesOnly=yes`, forwarding disabled, stripped agent/askpass env).
- Validates hostnames/IPs, POSIX usernames, clean remote paths, owner-only `0600` private keys (via `mochiba-private-files`), and root/owner-owned non-writable pinned `known_hosts` files both at catalog load and before every SSH invocation.
- Transfers zero-secret enrollment material (`ca.pem`, `worker.toml`, `endpoint`, `token`) exclusively over SSH stdin as a pre-allocated in-memory `Zeroizing` POSIX ustar tar archive into a `0700` lease directory (`<remote_base_dir>/mochiba-<uuid>`), unlinking `bootstrap/token` immediately after enrollment (`--timeout-seconds 90`) and on exit or `HUP`/`INT`/`TERM` signals via POSIX traps.
- Runs `gatehouse orchestrator enroll` and launches `gatehouse orchestrator daemon` rooted at `$LEASE_DIR` via optional `systemd-run --user` (`UMask=0077`) or a detached `setsid`/`nohup` fallback compatible with Linux and macOS.
- Tears down leases idempotently in `destroy` with symlink refusal, mandatory `lease.id` ownership checks prior to unit teardown or recursive deletion, `WorkingDirectory`-scoped `systemd-user` stop/KILL verification that fails closed on D-Bus errors, and full-width `ps -ww -o args=` plus monotonic `/proc/$PID/stat` (`ps -o lstart=` fallback) PID-reuse verification with process-group termination and verified `SIGKILL` exit polling.
- Enumerates only `lease.id`-tagged lease directories and `WorkingDirectory`-matching user units in `list_managed` for startup and periodic orphan reconciliation.

## Remote Host Requirements

- OpenSSH server reachable by the configured user and key, with a POSIX `/bin/sh` and `tar` available.
- Pre-installed executable `gatehouse` binary at `remote_gatehouse_bin`.
- Writable parent path for `remote_base_dir` (at least two path components, non-symlink).
- Optional user systemd instance (`systemd-run` and `systemctl`) when `use_systemd_run = true`.
