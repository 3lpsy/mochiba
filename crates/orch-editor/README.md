# mochiba-orch-editor

`Editor` starts a code-server for one session's workspace on a private Unix socket. `mochiba-orch-core`
launches it from `editor_connect` and hands the caller a connected `UnixStream`.

- It runs only as the daemon's own identity (`RuntimeIdentity::Current`). Other identities are
  rejected.
- code-server runs with `--auth none`, with telemetry, update checks and proxying off, a cleared
  environment, and a fresh 0700 temporary home that holds the socket, settings and extensions.
  code-server does no authentication of its own; the 0700 directory protects the socket.
- The executable is `GATEHOUSE_EDITOR_EXECUTABLE`, or `code-server` when it is unset.
- Startup waits up to 30 seconds for the socket. Output is never forwarded; only a fixed
  diagnostic category is logged.
- `close` and drop kill the whole process group. Unix only.
