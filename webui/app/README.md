# mochiba-webui-app

The Dioxus web UI, built to WebAssembly and served by Gatehouse from its public directory on the
same origin as the API. `main` installs browser logging and launches `auth::App`.

- `App` loads the cookie session, shows the login or re-login dialog, and owns the auth generation
  so a stale response cannot act for a newer sign-in. It sets and clears the RUM user through
  `mochiba-webui-provider-rum`.
- The workbench has the session list, transcript, composer, model and account pickers, agent
  switch, workspace panel (files, changes, usage, editor) and the terminal dock from
  `mochiba-webui-view-terminal`. Settings come from `mochiba-webui-page-settings`.
- It reaches the API only through `mochiba-webui-api`, with HTTP requests and polling and no
  WebSocket. The editor tab embeds the separate editor origin in an iframe.

The `rum-error-harness` feature binary and the `rum_error_bridge` example expose the real logging
and RUM calls to the browser journeys. `index.html` and `assets/` are the page shell and styles.
