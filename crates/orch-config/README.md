# mochiba-orch-config

Resolves the orchestrator configuration from defaults, a TOML file, `GATEHOUSE_ORCH_*`
environment variables and CLI flags, each layer overriding the one before.
`mochiba-orch` and the `gatehouse` development worker call `OrchestratorConfig::resolve`.

- The file comes from `--config` or `GATEHOUSE_ORCH_CONFIG`. Relative TOML paths resolve from the
  file and other relative paths from the current directory. Unknown TOML keys fail.
- `OrchestratorConfig` holds the data and session-home paths, backend, workspace roots, exact HTTPS
  Git origins, session limits, local identity allowlists, separate Docker, Podman and `[libvirt]`
  blocks and per-harness settings. `container()` returns the selected engine's block.
- The merged result is validated before it is returned: images must be pinned by sha256 digest
  (`mochiba-orch-image-ref`), at least one workspace root is required, and limits are range-checked.
- `resolve_with` takes an `Environment` (`MapEnvironment` in tests) and a base directory.
- `ConfigArgs` and the backend, network and identity-mapping enums come from `mochiba-cli`.
