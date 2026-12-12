# mochiba-api

The network-only client behind `gatehouse api`. `run(ApiArgs)` executes one command and prints JSON;
the `gatehouse` binary is its only caller.

- `Client` takes an HTTP(S) origin with no path, credentials or query, an optional extra PEM root
  and a timeout. It follows no redirects, sends only `/api/v1/` and `/health` paths and caps
  responses at 4 MiB. Errors carry a short status reason, never the response body.
- `login` reads the password from an environment variable, private file or standard input, never
  an argument, and saves the token in a private session file bound to the server origin.
- `bootstrap-dev` requires an administrator and imports development provider accounts (Claude and
  Codex auth files, an OpenCode endpoint) into an existing profile through the public API.

Session and token files must be regular, single-link, owned by the user and closed to group and
other. The server, store and vault crates are dev-dependencies for tests only.
