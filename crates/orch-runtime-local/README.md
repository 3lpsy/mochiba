# mochiba-orch-runtime-local

`LocalBackend` runs a harness as a child process on the orchestrator's own host. `mochiba-orch`
selects it for the `local` backend.

- The child gets a cleared environment plus the spec's variables, its own process group and
  `no_new_privs`. A Unix identity is applied with `setgroups`, `setgid` and `setuid` before exec.
- `LocalBackendConfig` admits the daemon identity if allowed, or a UID and GIDs that are all on
  the allowlists. Root users and groups are refused unless `is_root_allowed` is set.
- It reports only `ProcessExecution`. Container images, mounts, CPU limits and any network policy
  other than outbound are rejected.
- Memory maps to `RLIMIT_AS` and PIDs to `RLIMIT_NPROC`, which counts every process of that user.
- Signals go to the process group. `inspect` only knows processes this instance spawned.
- On non-Unix targets a launch that asks for an identity other than the current one or for any
  limit is refused, and signals are unsupported.
