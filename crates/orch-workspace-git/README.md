# mochiba-orch-workspace-git

Trusted Git acquisition and per-session workspace copies. It runs in Gatehouse and the
orchestrator, never inside a harness. Used by `mochiba-server`, `mochiba-orch-core` and `mochiba-orch-control`.

- `Repository::parse` accepts only HTTPS or SSH URLs without embedded secrets. `GitAcquirer`
  fetches only from trusted origins (SSH host keys must be pinned) into a bare repository inside a
  private 0700 cache.
- Credentials come from a `CredentialSource`, live only in a temporary home and are deleted with
  it. The result is a credential-free bundle `Snapshot` described by a SHA-256 `Manifest`.
- `import_snapshot` checks a downloaded bundle against its expected manifest. `materialize` places
  a snapshot in a new directory under an authorized parent and never overwrites a path.
- `mochiba-orch-control` implements `WorkspaceCredentialSource` and `WorkspaceArtifactSource` to fetch
  repository credentials and snapshots from Gatehouse.
