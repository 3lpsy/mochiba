# mochiba-orch

The orchestrator composition root, called by the `gatehouse` binary and its development worker.
It turns a resolved `orch_config::OrchestratorConfig` into drivers, one execution backend and an
`orch_core::SessionManager`.

- `build_driver_registry` registers the enabled Codex, Claude, OpenCode and Antigravity drivers.
- `build_execution_backend` picks the local, Docker, Podman, Firemage or libvirt backend.
- `build_session_manager` builds the policy from the configured workspace roots and Git origins,
  one profile, the enabled harnesses and their images, and the local UID/GID allowlists. It allows
  every session action and approval policy, so the Gatehouse assignment decides what a session gets.
- `run_standalone` runs `config`, `capabilities`, `probe`, `run`, `enroll` and `daemon`. `daemon`
  runs `orch_control::ControlLoop`; `--identity-dir` adds the remote credential broker, workspace
  sources and certificate renewal.
- `run --credential-env` reads only allowlisted API key names from the caller's environment.
