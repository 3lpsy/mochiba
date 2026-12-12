# mochiba-webui-page-settings

The web UI's settings area under `/settings/`, as Dioxus components over `mochiba-webui-api`.
`mochiba-webui-app` mounts `Settings { client, principal }` and links into it with `open_settings`,
`open_settings_page` and `is_settings_location`.

- Pages: me (account info, password, API tokens), profiles, accounts, providers, AI credentials,
  secrets, workspaces, skills, assets, orchestrators and enrollment, runtimes, networking, users,
  teams and rate cards, with list, record and edit routes, and an `/explain/<page>` concept page.
- The menu shows orchestrators, users and rate cards to administrators only, and the users and
  orchestrators pages refuse other accounts. The server still authorizes every request.
- `ProfileDrafts` and `ManagementDrafts` keep unsaved edits across navigation, held as context by
  the app. `ProfileReloadGuard` warns on a page reload while a profile draft is dirty.

The route parser rejects unknown pages, malformed IDs and extra path segments.
