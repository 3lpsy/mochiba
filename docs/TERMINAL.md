# Workspace terminals

A workspace terminal runs an interactive `/bin/sh` inside the session's runtime. It uses a real PTY, the session workspace and home, and the assigned session identity. The shell environment contains explicit terminal defaults and does not inherit orchestrator credentials.

The session owner needs the `terminal` action in both the session grant and the current profile. The orchestrator policy must also allow `Terminal`, and the session's orchestrator must advertise `RuntimeCapability::Pty`. Administrator status does not bypass ownership.

- **Local and Firemage**: host/guest PTY bound to the session workspace and Unix identity.
- **Docker and Podman**: in-container PTY via `<docker|podman> exec -i -t` inside the active session container.
- **Kubernetes**: in-pod PTY over the `pods/exec` WebSocket (`v5.channel.k8s.io`/`v4.channel.k8s.io`) with `CHANNEL_RESIZE`.
- **libvirt**: in-VM PTY multiplexed over the session's virtio-serial guest supervisor channel.
- **Firecracker**: in-VM PTY multiplexed over the session's vsock guest supervisor channel using base64-encoded frames.
- **Bubblewrap**: hardened sandbox PTY spawned via `bwrap` with `PR_SET_NO_NEW_PRIVS`, `memfd` secret delivery, and the session's network isolation policy.

Opening a terminal against an orchestrator that does not advertise `RuntimeCapability::Pty` fails fast with HTTP `501 Not Implemented` (`ApiError::Unsupported`). The Web UI displays `Terminal unavailable on this runtime` inline without offering a reconnect loop.

| Endpoint | Body or response |
| --- | --- |
| `GET /api/v1/sessions/{session}/terminals` | Terminal IDs visible to the current owner, excluding explicitly closed tabs. |
| `POST /api/v1/sessions/{session}/terminals` | `{terminal_id, columns, rows}` |
| `POST /api/v1/sessions/{session}/terminals/{terminal}/input` | `{request_id, bytes}` |
| `POST /api/v1/sessions/{session}/terminals/{terminal}/resize` | `{request_id, columns, rows}` |
| `DELETE /api/v1/sessions/{session}/terminals/{terminal}` | No body. |
| `GET /api/v1/sessions/{session}/terminals/{terminal}?after=0` | `{chunks: [{sequence, bytes}], next, is_closed}` |

IDs are UUIDs; byte fields are JSON byte arrays. Input is limited to 4096 bytes per request. Dimensions range from 1 to 500. Successful mutations return `{accepted: true}` after an orchestrator acknowledgement. Browser session cookies require the same CSRF header and origin validation as other mutations.

Each read returns up to 32 KiB. Pass the last `next` cursor to continue. Reading leaves the replay buffer available to other tabs. An older cursor returns the retained tail with `history_lost` set. The gateway keeps up to 5,000 lines, 8 MiB and 8,192 chunks per terminal, within a 64 MiB shared output budget. Earlier output from the least recently read terminals is evicted first. A phone or browser can reconnect through the same gateway instance. The session layout supports up to 50 PTYs across tabs and splits.

Input request IDs prevent duplicate consumption while the terminal remains attached. Input and output never enter the durable assignment spool. Do not retry uncertain keystrokes with a new ID. A control-stream disconnect closes the terminals; reconnect using a new terminal ID. The gateway retains output after a worker disconnect. On a browser disconnect, the PTY stays open for up to 30 minutes of inactivity. **Earlier** and **Latest** move through the replay. Closing a tab terminates its shells. Other tabs that already know a terminal ID can finish reading its output. A late resize succeeds without sending a command, and further input is refused. The gateway can evict the least recently read finished terminal when all 256 slots are in use. Ending a session closes its PTYs. A gateway restart clears volatile terminal output.
