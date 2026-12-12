# mochiba-cli

The clap command definitions for the one `gatehouse` binary. It only parses arguments; each command
runs in the crate that owns it. `Cli` has four subcommands:

- `new-id` prints a UUIDv7 for a new API resource.
- `server run` (`ServerArgs`), which the `gatehouse` binary hands to `gatehouse_server::serve`, and
  `server dev` (`DevArgs`), the binary's own development stack.
- `orchestrator` (alias `orch`): `enroll`, `daemon`, `config`, `capabilities`, `probe` and `run`,
  run by `mochiba-orch`, and `dev-worker`, which the binary runs. `ConfigArgs` and the backend
  selection enums also feed `mochiba-orch-config`.
- `api` (`ApiArgs`): login, logout, whoami, wait, raw HTTP verbs and `bootstrap-dev`, run by
  `mochiba-api`.

Secrets never travel as argument values: passwords, tokens, database URLs and client secrets come
from files, standard input or named environment variables.
