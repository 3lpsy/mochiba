# Workspace editor

Open **Workspace** beside the conversation. **Files** opens documents in persistent
tabs; **IDE** opens a hosted VS Code workbench against the agent session's exact
workspace or working tree. The conversation and its terminal remain available.
The IDE includes file search, language features, extensions, Git tools, and its own
terminal. **Open in tab** opens the same authorized editor in a separate tab.

## Browser IDE

Development Compose packages code-server 4.117.0 and Node 22.23.1. The default
Gatehouse and orchestrator services remain separate; an IDE starts on demand
inside the worker. Installations outside Compose can set
`GATEHOUSE_EDITOR_EXECUTABLE` to an installed code-server launcher. Dependencies
must use the configured package proxy. Compose includes the native file-copy
dependency required by the bundled Git extension. The worker skips the bundled
Copilot Chat automatic installation; other extensions remain available.

The development UI defaults to `http://localhost:8080`; the editor uses
`http://localhost:8081`. Configure Compose with `COMPOSE_PORT` and
`COMPOSE_EDITOR_PORT`, or use `gatehouse dev --editor-address ... --editor-origin
...`. Production `gatehouse server` accepts the same optional editor arguments
with `--browser-origin`; supply both editor arguments together. Its editor
listener binds loopback behind the ingress. The editor origin must differ from
the application origin. Production reverse proxies must preserve HTTP upgrades and use distinct HTTPS origins.
The editor listener exposes editor traffic only, without Gatehouse API routes.

Every launch requires the current owner's profile and session grants for
`Terminal`, `BrowseFiles`, and `WriteFiles`. Gatehouse gives the browser a random,
expiring editor capability tied to its parent login or API token. Each HTTP
request and active stream checks current authorization. Revocation closes streams
and stops an editor once it has no other valid browser lease.

The orchestrator starts code-server with a clean environment and private editor
home. A private Unix socket carries HTTP and WebSocket traffic through its outbound
mTLS connection. Browser cookies and authorization headers never reach code-server.
Session stop and worker disconnect terminate the editor and its child processes.
Editor settings and extensions last for that process's lifetime.

The current adapter supports trusted current-user local sessions, including the
shared-container development worker. It has the same OS access as the session's
terminal; a private home and separate browser origin do not add OS sandboxing.
Dedicated-user, container-per-session, and restricted-network editor adapters are
not implemented. Unsupported policies are rejected without falling back to host
execution.

## Document tabs

Select a file under **Files** or **Changes** for a syntax-highlighted preview or
inline edit beside the agent. **Edit** and **Save file** (or **Ctrl/Command+S**)
require `WriteFiles` and runtime support. This view opens and saves complete UTF-8
files up to 1 MiB via chunked transfers (`ReadChunk` and chunked overwrite).
Binary and larger files remain read-only here; use the IDE for larger source files.
Hovering any line reveals a `+` gutter control to add an inline review note
directly to the conversation draft, and **Ask agent about file** appends the file
reference or active edit selection.

Saving checks the file version returned by the read. An opt-in **Autosave** toggle
debounces writes by 500 ms and pauses immediately on a version conflict, displaying
a conflict banner with **Reload latest** so concurrent edits are never silently
overwritten. Reload and close ask before discarding unsaved edits. Drafts survive
session navigation while signed in; browser restart and logout clear them. See
[filesystem behavior](FILESYSTEM.md).
