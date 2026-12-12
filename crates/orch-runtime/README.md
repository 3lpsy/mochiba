# mochiba-orch-runtime

Backend-neutral launch and supervision contracts. The local, Docker and Podman backends, the
`mochiba-orch-secrets` and `mochiba-orch-network` backend wrappers and every driver build on it.

- `ExecutionBackend` has `kind`, `capabilities` (only mechanisms actually enforced),
  `ensure_supported`, `spawn`, `inspect` and `destroy`. `RunningProcess` covers stdio, signals and
  `wait`. `ensure_process_terminated` closes stdin, sends TERM, then KILL after the grace period.
- `LaunchSpec::ensure_valid` bounds arguments, environment, mounts and ports, requires absolute
  paths without `.` or `..`, and requires digest-pinned images (`mochiba-orch-image-ref`).
- `EnvironmentVariables` accepts portable names only. `SecretString` prints as `[REDACTED]`,
  zeroizes on drop and is exposed only at the injection boundary.
- `prepare_auth_files` writes at most one validated Claude or Codex subscription login into the
  private session home through directory descriptors, as a new 0600 file owned by the session
  identity. Unix only.
