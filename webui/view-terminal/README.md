# mochiba-webui-view-terminal

The web UI's session terminals, as Dioxus components over `mochiba-webui-api`. `mochiba-webui-app`
mounts `TerminalWorkspace` for one session and actor.

- `TerminalWorkspace` shows up to 8 tabs, each a grid of up to 5 columns and 5 rows of shells,
  within the session's 50-terminal limit. Its toolbar sets the font size, 9 to 24 px.
- Each pane opens its shell with `terminal_open`, sends queued input and resizes over REST, and
  streams live PTY output and state frames over SSE into a `vt100` screen with automatic
  `terminal_output` fallback polling. A restored pane reattaches to its existing shell and reports
  an exited or expired one.
- Layouts and `SavedTerminals` (open sessions and font size) live in `sessionStorage` per actor,
  capped at 32 KiB and validated on load. Closing the last tab or unmounting clears the layout.

A hidden textarea with a one-space sentinel captures mobile keyboard input; `keys::encode` maps
keys to terminal bytes.
