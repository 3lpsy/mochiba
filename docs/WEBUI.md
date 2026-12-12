# Web UI

The browser client is a Rust/Dioxus SPA. Cargo builds WebAssembly and
`wasm-bindgen` produces the browser bindings. Gatehouse serves `dist` on the same
origin as its API. No JavaScript component framework or Node frontend build is
required.

For local development, copy `.env.example` to `.env`, set the required password
and dependency proxy configuration, then run:

```sh
just image-compose-build
just image-compose-run
```

Open `http://localhost:8080`. Root `.env.example` describes native Claude/Codex
auth files, provider keys, workspace mounts and image settings. Compose runs separate Gatehouse and orchestrator services. Harnesses run as
child processes inside the orchestrator container, connected to Gatehouse over mTLS. Production deployments should select an appropriate runtime and
credential grants.

Browser login requires the configured origin exactly. With Compose defaults,
open `http://localhost:<COMPOSE_PORT>`; substituting `127.0.0.1` causes a 403
before password validation. The development password initializes the first
account only. Changing it in `.env` does not reset an existing database account.

Without containers, build with `just cargo-ui-build` and run `cargo run -p mochiba-gatehouse --
server dev` with the relevant variables exported; `just` build recipes read the exported
environment too, and root `.env` serves only the Compose stack and Forgejo recipes. Development startup creates its SQLite database,
local profile, password account, private CA and enrolled worker. Harness binaries
must be available in PATH or configured with `GATEHOUSE_ORCH_*_EXECUTABLE`.

## Workbench

The left session list and right workspace panel collapse independently. The
workspace panel contains Files, Changes, Usage, Network, IDE, Tools, and Preview tabs. Press
**Ctrl/Command+Shift+6** to jump directly to the live **Network** egress traffic tab. On a phone,
the side panels open as overlays. The conversation occupies the center. The composer
and terminal share the lower section. Terminal output uses the Rust `vt100`
parser, including colors and cursor state. Keyboard input, paste, resize and mobile
text input work directly through the session's authorized PTY across local, Firemage, Docker,
Podman, Kubernetes, libvirt, Firecracker, and Bubblewrap runtimes that advertise `Pty`. When a runtime disables
or lacks `Pty`, the terminal dock shows `Terminal unavailable on this runtime` inline without a
reconnect loop. Unsupported runtime or network-policy combinations reject terminal creation. Opening
or toggling the terminal dock, adding tabs, splitting panes, or reconnecting a shell never steals
focus from the message composer. Selecting output inside a live or exited terminal enables **Ask
about selection** (or **Ctrl/Command+Shift+L**) to append a fenced snippet with its terminal tab and
pane attribution directly into the active session's draft without overwriting existing text.

New sessions can open without a prompt. Profile, harness and workspace controls
sit above the composer. Model selection sits beside the input. Existing sessions
send model changes through their provider adapter and show a pending state until
provider confirmation. Codex/OpenCode confirm their selection when the next turn
is accepted. Ctrl+Enter or Command+Enter submits the draft. For new threads,
enabling **Background** submits the launch asynchronously, restores a fresh
composer draft immediately, and tracks launch progress in a workbench strip that
survives navigating to other sessions or Settings.

Files and images can be picked, dropped or pasted, previewed, removed, sent and opened from
the persisted conversation. Attach up to 100 files per message. Images may be up to 10 MiB each
with dimensions up to 8192x8192; up to 4 inline images per turn reach the provider directly,
remaining images and files are staged in `.mochiba-attachments`, and server-generated thumbnails
are bounded to 160 KiB. General file attachments may be up to 50 MiB each. Pasting more than
32 KiB of plain text automatically converts the pasted block into a removable file attachment.
Uploads accept validated PNG, JPEG and WebP raster images alongside general files, and attachment
access is session-owner scoped. File exploration, empty-file creation, and uploads operate on the
live authorized workspace; workspace uploads accept files up to 50 MiB via 256 KiB chunked
transfers without overwriting existing files. The inline file viewer and syntax-aware editor open
and save UTF-8 text files up to 1 MiB via chunked transfers (`ReadChunk` and chunked overwrite
with optimistic `expected_version` checks), supporting line-target jumps, inline line comments
sent to the composer draft, and an opt-in 500 ms debounced **Autosave** toggle that pauses on
version conflicts.

Completed assistant turns with workspace checkpoints render a compact changed-file summary card
showing file counts, per-file line additions and deletions, clickable file chips, and an
**Open diff** action that opens the Changes tab directly in that turn's diff scope.

Conversation messages and their delivery status persist in Gatehouse. A harness
acceptance is distinct from turn completion. Composer drafts, uploaded session
attachment references, stashes, and unsaved workspace file editor drafts persist
across page reloads in `actor_id`-namespaced browser `localStorage` and are cleared
on explicit sign-out. While the sign-in overlay is open the workbench sends no request; polling,
terminals and file operations wait and continue after sign-in. Retried messages keep their command identity when the payload has
not changed.

Settings expose profiles, providers, accounts, credentials, grants, teams, user
access, OIDC identity linking, skills/assets, API tokens, and internal rate cards.
Usage separates observed counters, final turn totals, subscription allowances,
and internal estimates. Missing counters remain unknown. Private session data
remains owner-only, including when the other signed-in user is an administrator.

## Validation and current boundaries

`just cargo-ui-check` and `just cargo-ui-clippy` validate browser compilation.
`just cargo-ui-test` covers state reducers, request construction and terminal rendering.
`just cargo-ui-e2e` runs Chromium against a real Gatehouse development server, real mTLS
worker in a separate process and a real PTY with a mocked Claude executable. No provider account is used.
The test covers sign-in, session creation, messages, model switching, image
preview/history, filesystem access, responsive layouts and logout.

The browser IDE runs code-server through Gatehouse's authenticated HTTP/WebSocket
relay against the session workspace. Default Compose includes it; native browser
tests can enable it with `MOCHIBA_BROWSER_EDITOR_EXECUTABLE`. Desktop editor
launch through a local helper remains planned. OIDC requires an externally
configured identity provider. Container/VM runtime qualification and real provider
account compatibility need their respective integration environments. This UI
is not a claim of complete T3 Code feature parity.

CI runs the journeys in a separate browser gate against the exact UI bundle it built
([CI](internal/CI.md)). Its pinned worker image supplies Rust with the WebAssembly
target, the lockfile-matching `wasm-bindgen` CLI and a matched Chrome and driver. The gate fails when tooling or assets are missing; it never skips the
journeys or installs tools from public registries.

## Management and workspaces

Settings includes profiles, provider connections and accounts, write-only
credentials with user/team grants, named team membership, user access, profile
skills/assets, orchestrator status/revocation, and scoped API tokens.
Administrators manage infrastructure and shared resources; personal credentials
and accounts remain private. Profile edits affect future sessions. A new profile
needs an orchestrator enrolled for it before it can launch work.

Provider accounts are independent of harness executables. Select an account next
to the session configuration and choose a model beside the message input.
Runtime discovery supplies available models; custom model entry remains an
explicit fallback. Returning from Settings refreshes launch configuration.
**Refresh setup** also refreshes accounts and credentials while retaining
selections. See [provider setup](PROVIDERS.md) for native Claude/Codex auth imports,
custom endpoints, and the session-local refresh limitation.

The conversation renders Markdown, provider thinking, tool events, and turn
summaries. Raw provider HTML is escaped and remote Markdown images do not load.
Subscription allowance windows appear when the provider emits them; token
observations do not imply a subscription charge. Missing usage remains unknown.

The [workspace editor](WORKSPACE-EDITOR.md) provides version-checked saves and a
session terminal. The workbench terminal accepts desktop keyboard/paste and
mobile text/IME input directly, with no separate shell-command form. Native phone
keyboard behavior still needs device qualification.

## Browser preview

Active sessions on a `ServiceTunnels`-capable local orchestrator expose a **Preview**
tab in the right workspace panel. Use quick port presets (`3000`, `5173`, `8000`,
`8080`) or enter a custom port (`1024` to `65535`) and relative path (such as `/` or
`/app`) to open a running dev server inside a sandboxed iframe. Multiple preview ports
can run on one session, with a selector to switch between them. The toolbar also
provides **Desktop**, **Tablet 768px**, and **Mobile 390px** viewport toggles,
**Reload**, **Open in tab**, and **Stop preview**. The preview iframe stays mounted
when switching to Files or Changes and closes when the session ends.

Preview traffic runs through Gatehouse over the orchestrator's mTLS control connection
on a third dedicated origin distinct from both `browser_origin` and `editor_origin`.
Configure Gatehouse with `--preview-address` (`GATEHOUSE_PREVIEW_ADDRESS`) and
`--preview-origin` (`GATEHOUSE_PREVIEW_ORIGIN`); `gatehouse dev` defaults to
`127.0.0.1:8082` and `http://localhost:8082`. Enable service tunnels on local
orchestrators with `GATEHOUSE_ORCH_NETWORK_SERVICE_TUNNELS=true`,
`--network-service-tunnels`, or `[network] service_tunnels = true` in
`orchestrator.toml`. Container and VM backends fail closed when service tunnels are
requested. Gatehouse strips session cookies, auth headers, `Clear-Site-Data`,
`Strict-Transport-Security`, and RFC 9110 hop-by-hop / `Connection`-nominated headers
across the preview proxy, enforces a 16 MiB streaming request body limit, blocks internal
proxy/MCP/Gatehouse ports (plus any `[network] reserved_loopback_ports`), and revokes live
HTTP and WebSocket preview streams immediately when stopped or when the session ends.
Because preview leases share a single `preview_origin` separated by `/p/<token>/` path
prefixes while allowing `allow-same-origin` scripts, untrusted apps opened concurrently in
the same browser share origin-scoped client storage (`localStorage`, `IndexedDB`,
`CacheStorage`) and cross-frame DOM access on `preview_origin` (while remaining isolated
from Gatehouse's `browser_origin` and `editor_origin`).

`just cargo-ui-e2e` exercises the real HTTP server, mTLS orchestrator, filesystem and PTY
with mocked providers. It also creates profiles, assets, credentials, provider
accounts, teams and API tokens through the UI. Docker/Podman development builds
remain container-only via `just image-compose-build` and
`just image-compose-run`.

Profile creation and editing use dedicated pages at `/settings/profiles/new` and
`/settings/profiles/{id}`. The list lives at `/settings/profiles`; save returns there.
Back/forward navigation retains unsaved profile drafts in the current workbench.
Cancel asks before discarding changes, and reload warns when drafts would be lost.
Provider and account create/edit forms also use dedicated pages. Their drafts,
team drafts, and rate-card drafts survive settings navigation. Drafts are kept in
memory and are cleared on sign-out.

Settings groups the pages under Personal, Agent setup, Workspace, Infrastructure
and Organization. On narrow screens, Browse pages opens the same navigation.
Administrative pages require administrator access. My account has Info and
Security tabs, with the password form and API tokens under Security.
A personal default profile is saved under Info and used for new session drafts.
An unavailable default is retained while an authorized available profile is used.

The Workspace group includes **Git Connections** (`/settings/git-connections`) for
live database-backed Git hosting connections alongside read-only static entries,
**Secrets** (`/settings/secrets`) defaulting to credentialless `Egress proxy` (`egress:<slot>`)
alongside `Environment` (`Direct Env (Legacy)`), `Git repository` (with optional in-session
`Git SSH Proxy` `git-ssh:<slot>` delivery), `Git hosting`, and `Notification` credential types,
**Networking** (`/settings/networking`) with ordered L7 and Git SSH policy builders, curated
one-click service presets, inline `+ New secret` slot creation, TOFU SSH host key probing, an
embedded dry-run policy simulator with near-miss diagnostics and shadow warnings, one-click
profile revision attachment, and an admin **Monitor** tab (`/settings/networking/monitor`) for
live global traffic inspection and rule promotion, and **Workflows** (`/settings/workflows`) with
5-field cron schedule previews and collapsible per-workflow webhook trigger panels.
**My account -> Info** manages dynamic `ntfy` and HTTPS webhook notification
destinations with inline test-send results alongside event rules. In the workbench,
the workspace picker footer provides **Clone repository**, the Changes panel offers
**Publish local repository** for unconnected local Git repos, and the command
palette jumps directly to Git connections, Clone repository, Notifications, and
Workflows.

Profiles have Harnesses, Approval Policies, Session Permissions, Execution Target,
Network Access, Skills, Secrets, MCP Servers, and Agent tools tabs. The **Secrets** tab binds Vault
credentials using `Credentialless (Egress Injected)`, `Git SSH Proxy (Filtered Agent)`, or
`Direct Env (Legacy)` (with explicit warning banner) delivery modes. Network Access includes a **Require verified network isolation** toggle backed by `RuntimeCapability::NetworkIsolation`; the composer filters orchestrators against required capabilities and shows inline guidance when no connected orchestrator advertises verified isolation. Machine detail pages render reported `RuntimeReport.limitations` alongside capability badges. Managed and Git workspaces can target local, Firemage, Docker, Podman, Kubernetes, libvirt, and Firecracker profiles when orchestrators advertise staged Git workspace support, while borrowed local directories remain restricted to local/Firemage worker identities. Skills can contain written content, an HTTPS URL,
or a public GitHub/GitLab repository path. Gatehouse caches remote content; Refresh
updates future sessions and preserves the previous cache if fetching fails.
The orchestrator installs enabled skills in each harness's native directory.
Assets retain explicit destinations for general file injection.

The model menu supports keyboard selection and dismissal. Model changes awaiting
confirmation prevent sending with an unexpected model. Composer attachments use
an icon and support image upload, paste, and drop. Top-bar controls toggle the
bottom terminal and right workspace section. Effort remains the agent's default
when its adapter does not expose an effort control.

The UI build also requires `npm_config_registry` pointing at the HTTPS dependency
proxy for the hash-pinned browser RUM SDK. The SDK is served locally but initializes
only after an authenticated session supplies enabled runtime settings. See
[logging and telemetry](LOGGING.md) for enablement and privacy boundaries.

## Voice dictation

Choose the microphone in the composer, then **Start dictation**. Stop to append the transcript to the current draft. Cancel or leave the thread to discard the recording. You can edit the draft before sending, or enable **Auto-send after dictation** in **Settings -> My account -> Info -> Voice** to submit completed dictations directly. Each recording is limited to one minute.

With a speech service configured on the server, browsers record WebM/Opus or MP4 audio. The browser sends at most 1 MiB to the authenticated voice endpoint (`POST /api/v1/browser/voice` or `POST /api/v1/browser/voice/transcribe`). The server forwards it to the configured service and returns the text. Mochiba keeps neither the recording nor the transcript on the server. The service's own retention policy applies.

For a self-hosted or hosted transcription service, set `MOCHIBA_TRANSCRIPTION_URL` to the full HTTPS transcription endpoint and `MOCHIBA_TRANSCRIPTION_MODEL` to the model identifier. `MOCHIBA_TRANSCRIPTION_TOKEN_FILE` optionally specifies the absolute path to a bearer-token file. The endpoint must accept multipart fields `model`, `file` and `response_format=json` and return a JSON object with a `text` field. It must support the audio formats your browsers record. [Transcription endpoint contract](https://developers.openai.com/api/reference/resources/audio/subresources/transcriptions/methods/create)

Without a configured endpoint, Mochiba uses the browser's speech recognizer where available. The dialog identifies this before recording because the browser may process audio with its own service. On browsers without either option, **Use keyboard** focuses the draft for keyboard dictation. Microphone features need HTTPS or localhost. [Browser speech recognition](https://developer.mozilla.org/en-US/docs/Web/API/SpeechRecognition)

## Voice conversation mode

In an active session, choose the waveform button beside the microphone to open the non-blocking **Voice conversation** bar above the composer. The bar stays docked while you inspect streaming tool calls, diffs, files, and approval prompts, and submitting spoken turns never overwrites unsent typed drafts or staged image attachments.

When server STT is configured, the browser uses Web Audio two-stage onset and confirmation voice activity detection (VAD) to capture speech cleanly, discard short clicks or coughs, and commit utterances after the configured silence timeout. When server STT is not configured, it falls back to browser `SpeechRecognition` and degrades cleanly if concurrent microphone capture is unavailable.

For server text-to-speech (TTS), configure an OpenAI-compatible `/v1/audio/speech` endpoint (compatible with Kokoro-FastAPI, OpenedAI-Speech, Piper HTTP wrappers, Speaches, and Coqui/XTTS wrappers) using environment variables or `mochiba-gatehouse server` flags:

- `GATEHOUSE_VOICE_TTS_URL` / `--voice-tts-url`: HTTPS endpoint URL (no credentials, query, or fragment).
- `GATEHOUSE_VOICE_TTS_ALLOW_LOOPBACK` / `--voice-tts-allow-loopback`: permit plaintext `http://localhost`, `http://127.0.0.1`, or `http://[::1]` for local development (default `false`).
- `GATEHOUSE_VOICE_TTS_TOKEN_FILE` / `--voice-tts-token-file`: optional absolute path to a bearer-token file re-read per request for secret rotation without restarts.
- `GATEHOUSE_VOICE_TTS_MODEL` / `--voice-tts-model`: upstream model identifier (default `tts-1`).
- `GATEHOUSE_VOICE_TTS_DEFAULT_VOICE` / `--voice-tts-default-voice`: default voice name (default `alloy`).
- `GATEHOUSE_VOICE_TTS_VOICES` / `--voice-tts-voices`: comma-separated closed voice allowlist (up to 64 voices).
- `GATEHOUSE_VOICE_TTS_FORMAT` / `--voice-tts-format`: audio format (`mp3`, `opus`, `wav`, or `webm`; default `mp3`).
- `GATEHOUSE_VOICE_CONVERSATION_MODE` / `--voice-conversation-mode`: enable or disable the hands-free conversation toggle in the Web UI (default `true`).

Completed assistant replies are sanitized for speech (with optional code-block omission) and chunked so the first sentence starts playing quickly while subsequent chunks prefetch. Without server TTS, the bar falls back to browser `speechSynthesis`. Speaking above the barge-in threshold, pressing **Space** (when focus is outside text inputs, buttons, and terminals), or clicking **Interrupt** immediately cancels playback or an in-flight turn and returns to listening. Pending approvals announce `"Approval needed on screen."`. Pressing **Escape** while focused inside the voice bar, clicking **End**, switching sessions, opening Settings, or leaving the page releases the microphone and stops all audio playback.

Voice preferences (voice selection, speaking speed, silence timeout, mic sensitivity, minimum speech duration, skip code blocks, auto-send after dictation, and push-to-talk) are editable from both the bar's **Settings** popover and **Settings -> My account -> Info -> Voice**, and are stored locally in browser `localStorage`. Audio clips, transcripts, and synthesized speech bytes stay strictly in server memory and never reach disk, database storage, harness workers, or sandboxes.

## Thread organization and search

Session options can pin, settle, snooze or archive a thread and move it to a
named project. The sidebar groups threads by section and project. Search and
commands in the toolbar opens with Ctrl/Command+K. It searches thread titles,
projects, submitted messages, assistant replies, and workbench commands
(navigation, workspace tabs, turn diff, terminal and composer focus, voice
controls, pending request approval, and background thread submission). Each
search page returns up to 20 matching messages. Use the arrow keys and Enter to
run a command or open a result, or tap it. Manage and rebind all workbench
shortcuts with conflict detection under **Settings -> Keybindings**
(`/settings/keybindings`), persisted per account in the current browser.

**Settings → Appearance** (`/settings/appearance`) selects dark, light or system
colors for this browser. The palette shows the current workbench colors. Import a VS Code theme JSON with a `colors` object, or a CSS
`:root` palette. Supported variables are `--canvas`, `--text`, `--panel`,
`--raised`, `--border`, `--accent` and `--muted`. Values are hexadecimal colors.
Reset imported colors to return to the built-in palette.

## Composer suggestions

Type `@` to browse workspace files, available model names and your threads. Choose a directory to browse it. `@model:` and `@thread:` narrow the menu. `$` lists skills selected by the session profile. These references insert text into the draft; selecting a model reference leaves the session model selection intact. A saved Git workspace also accepts numbered `#` pull-request references.

Choose a suggestion with the arrow keys and Enter or Tab. Escape dismisses the menu. Type `/stash` before or after a draft and select the command to save text and uploaded attachments into a persistent 100-slot stash. `/recall` restores the latest stash for the current thread (reconciling uploaded attachments against the server), and `/stashes` or the **Stashes** button in the composer action bar opens the searchable Stash Manager drawer to restore, delete, or clear saved stashes across threads. In an open session, send `/goal <objective>` to edit a goal and its completion condition before starting it.

## Installable PWA and reload-safe drafts

Gatehouse ships an installable Progressive Web App shell served directly from the binary:

- **Manifest and icons**: `/manifest.webmanifest` declares a standalone true-black (`#000000`) app shell backed by embedded SVG and PNG icons at `/icons/*` with zero external CDN fetches.
- **Service worker boundaries (`/sw.js`)**:
  - **Network-first (`cache: "no-cache"`)** with offline cache fallback for mutable unhashed bundle assets (`/app.css`, `/webui.js`, `/webui_bg.wasm`, `/manifest.webmanifest`), avoiding WASM/JS version-skew crashes across upgrades.
  - **Cache-first** only for immutable icons and local font files.
  - **Strict bypass** (never intercepted or cached) for `/api/*`, navigation requests, non-GET requests, cross-origin requests, `Authorization` headers, and responses carrying `no-store` or `Set-Cookie`.
  - **Push notification navigation**: Clicking a browser push notification focuses an existing same-origin Gatehouse window and navigates in-app (or opens `/sessions/<id>` directly when closed) under a strict URL allowlist (`/`, `/settings/me`, and `/sessions/<id>`).
- **Reload-safe browser persistence**:
  - Keys are namespaced per signed-in `actor_id` under schema `v1` (`gatehouse.v1.<actor_id>.*`), with bounded caps, LRU eviction on `QuotaExceededError`, and synchronous `pagehide`/`beforeunload` flushing.
  - **Composer drafts**: Text and uploaded (`Ready`) attachment references survive page reloads. On hydration or stash recall, uploaded attachments are reconciled against `GET /api/v1/sessions/<id>/attachments`; attachments swept on the server are marked expired so you can remove or re-attach them before sending.
  - **Launch preferences**: Workspace, harness, account, model, and explicit profile selections persist across reloads and are validated against live catalogs on load. Implicit default profiles are omitted so server-side **Default profile** preferences remain authoritative.
  - **Workspace file editor drafts**: Dirty text edits are stored by `(session_id, path, base_version)` (up to 20 files, 256 KiB per file). Reopening a file recovers unsaved edits with a recovery banner (and warns if the file changed on disk since the draft was saved while preserving optimistic-lock revision checks). Read-only or ended sessions keep the viewer in read-only mode while letting you copy or discard the recovered draft. Renaming or deleting files/directories updates or removes matching drafts immediately.
  - **Sign-out hygiene**: Explicit **Sign out** immediately clears all `actor_id`-scoped persistence keys from `localStorage`. Transient session-expiry reauthentication preserves unsent drafts.
### Turn checkpoints

Each completed turn has a restore action. Start a fresh session on the desired
worker and select it from the source turn. Its first message receives the saved
context. Earlier turns remain readable under **History from checkpoint**. Future
turns, provider credentials and native harness login files stay in their
respective sessions. Conversation recovery works after the source worker exits.

Managed Linux workspaces with file grants can include a portable file snapshot.
Workers apply workspace exclusions and Git ignore rules and exclude credential
directories, links and mount crossings. Restore into an empty managed workspace.
A retry accepts identical files. A conflicting file stops the restore. File
capture currently covers up to 4,096 entries, 8 MiB per file and 32 MiB overall
within a 4 MiB compressed archive. A replacement worker downloads the saved files
in 256 KiB chunks and verifies the complete archive before restoring it. A changed or oversized tree leaves the
conversation checkpoint available on its own.

Open **Follow-ups** below a thread's composer to queue the draft, pick a local start time, or repeat it hourly, daily or weekly. Queued text stays in the gateway across restarts. A grant change or offline worker pauses delivery. The queue follows the active session when switching agents in a conversation. After dispatch, the worker's acknowledgement advances a repeat schedule. A rejected message remains visible for review. You can cancel a queued occurrence before dispatch. Once sent, you can dismiss its delivery or stop future repeats.

While a supported worker is producing a turn, **Steer current turn** delivers the draft to that turn. Codex checks the expected provider turn identifier. Claude receives streaming input at its normal priority so running tools can finish. A changed turn rejects stale steering. Attachments can be sent with the ordinary composer.

**Fork from this turn** starts an independent session on the selected worker. It keeps
the current approval policy and obtains fresh credential leases. Managed forks get their
own scratch workspace. Other execution profiles require a separate authorized directory.

Use **Set a goal** to give a thread an objective, a completion condition, a turn limit
and a deadline. The gateway sends one turn at a time under the original approval policy.
The agent ends the goal by reporting the condition met. You can pause future turns,
mark the goal complete yourself or stop it. Closing the browser leaves the goal running.

## Planning a change

Select **Plan** before sending the first message or between turns. The button stays selected until you turn it off. A proposed plan remains in the transcript after you return to regular work. Sending another message in regular mode uses the session’s granted permissions.

Codex uses plan collaboration mode with a read-only sandbox and requires a selected model. Claude uses its plan permission mode. Profiles that deny all permission prompts keep that restriction, so Claude planning is unavailable with those policies. OpenCode uses the workspace’s visible primary `plan` agent when available. Its configured default handles regular prompts.

From **Turn actions**, choose **Delegate a task** to send work to a separate agent.
Select its worker, account and model. Reviewer mode restricts the child to an approval-
prompting policy allowed by the profile. **Delegated tasks** links each assignment
to its own thread for approvals, tool output and results.

Use **Add another model** for up to four targets per task. Each gets the same prompt,
independent admission and its own thread. Select a separate registered Git worktree
or scratch workspace for each child. **Compare answers** shows each model’s reply
beside its peers on wide windows and stacks the replies on narrow screens.

**Revert this thread** keeps the original thread URL and makes the restored worker active.
Queued follow-ups resolve against that worker’s current grants. A revert refuses to
replace a live, busy turn or a head that changed after you opened the form. The gateway
retains the previous revision for audit and records cleanup for superseded workers.
An active goal moves to the restored worker paused, with its remaining limits.

For Git configuration, inline comments and hosted pull requests, see [Source control](SOURCE-CONTROL.md).

Personal scheduled and manual workflows are described in [Workflows](WORKFLOWS.md).
