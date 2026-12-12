# Declarative configuration API

This page is the reference for clients that manage a Gatehouse server declaratively, such as a
Terraform or OpenTofu provider. It lists every configuration kind, the routes that read, write
and delete it, and the rules those routes share. The Rust types named here are the source of
truth for each `value`; every one of them rejects unknown fields.

## Conventions

- **Authentication.** Every route takes `Authorization: Bearer TOKEN`. A machine client uses a
  [service token](#service-accounts-and-tokens) from the seed file.
- **Records.** A record is `{revision, value}`. `revision` is a positive integer that grows with
  every write.
- **Writes.** `PUT` takes `{expected_revision, value}`. `expected_revision: null` creates the
  record and answers 409 if it exists; a deleted record can be created again. A number replaces
  the record only at that revision and answers 409 otherwise. The id in the path must equal
  `value.id` (400 otherwise).
- **Ids.** A client-chosen id is 1 to 128 bytes of letters, digits, `_` and `-`, and starts with
  a letter or digit; any other id answers 400 on every route. Some kinds allow less, such as
  rate cards (107 bytes) and worker templates (60 bytes).
- **Rate limits.** No configuration write answers 429. Only event streams, test sends, web push
  and workflow webhooks are limited.
- **Deletes.** New deletes take `?expected_revision=N` and answer 204 with no body. They answer
  404 when the record is absent or deleted, 409 when `N` is not the current revision, and 409
  while another record or a live session names the target. A live session is one whose status
  is not `completed`, `failed`, `stopped` or `reconciliation_required`. Deletes are
  administrator-only unless the kind says otherwise, and are logged.
- **Errors.** Every refusal answers `{"error": "<message>"}`, including malformed bodies and
  query strings. The status codes:

| Status | Meaning |
| --- | --- |
| 400 | Invalid input: a failed validation, an id mismatch, a missing or malformed query parameter, or a body that is not JSON |
| 401 | No token, or the token is expired, revoked or belongs to a disabled user |
| 403 | The caller lacks the right (most writes need an administrator) |
| 404 | The record does not exist or is deleted |
| 409 | Revision mismatch, a record that already exists, or a reference that blocks the change |
| 413 | Body over 2 MiB |
| 415 | `Content-Type` is not `application/json` on a body route |
| 422 | JSON of the wrong shape, including an unknown field |
| 503 | The server cannot serve the kind now (for example credentials without a vault) |

## References

A field that names another record is either a dependency or an allow-list.

- A **dependency** is something the holder cannot work without. While it names a record, that
  record's delete answers 409. Delete the holder first, or remove the field.
- An **allow-list** permits the record it names and is a permission keyed by id. It never blocks
  a delete and is left in place when the named record goes. When written it needs only a
  well-formed id, so it may name a record created later. A record that exists must still be
  usable: an allowed profile must be enabled, and an allowed team active.
- At use time both must hold: the holder allows the record, and both records exist.

So records that name each other are created in one pass, allow-list holder first, and deleted in
dependency order. For example, create a tunnel that allows profile `P`, then create `P` naming
the tunnel; delete `P`, then the tunnel. A profile, team or other record created again under an
id an allow-list still holds regains that permission. Only administrators choose these ids;
remove the entry to withdraw the permission.

| Deleted record | Dependencies (refuse the delete) | Allow-lists (never refuse) |
| --- | --- | --- |
| Profile | a provider account's `allowed_profiles`; a git connection's `profile` (stored or file); a worker template's `profile_id` (stored or file); an unrevoked machine; an unexpired enrollment; a live worker lease; a live session | `allowed_profiles` of credentials, tunnels and workspaces; a profile's `agent_tools.allowed_target_profiles`; a user's or token's `principal.profiles` |
| Credential | a provider account's `credential_id`; a profile's `secret_bindings` or any other `credential_id` in a profile; a git connection's `api_credential_id` or `push_credential_id`; a skill's `credential_id`; an MCP server's `env_credentials` or `header_credentials`; a notification destination's `credential_id`; a workspace's `credential_id`; a live session; an unexpired lease | none |
| Provider | a provider account's `provider_id`; a credential's `metadata.ai.provider_id`; a live session through one of its accounts | none |
| Provider account | a live session started through it | none |
| Team | none | a workspace's `access.teams`; a credential grant to the team |
| Skill | a profile's `skill_ids` | none |
| MCP server | a profile's `allowed_mcp_server_ids` | none |
| Network policy | a profile's `runtime.network`; a tunnel's `policy_id` | none |
| Network tunnel | a profile's `tunnel_ids` | none |
| Worker template | a live lease; a workflow that is not archived and targets it | a profile's `agent_tools.allowed_worker_templates` |
| Workflow | a queued or active run | none |
| Workspace | a placement on a machine; a worktree made from it | none |
| Rate card, notification destination, git connection | none | users' notification rules (destinations) |

Users are never deleted. Disabling one ends its sessions and tokens; grants and allow-lists
naming it stay in place.

## Service accounts and tokens

A provider authenticates as a password-less service user with a non-expiring token. Both are
declared in the [seed file](SEEDING.md) (`[[users]]` and `[[api_tokens]]`); no HTTP route mints a
non-expiring token.

- The token's secret is the content of its `value_file` (32 to 256 characters), stored by SHA-256
  digest like every other token.
- A service token carries the user's current rights on every request: changing the user's
  `is_admin`, `profiles` or `targets` changes what the token can do, and disabling the user
  refuses it (401).
- It appears in that user's `GET /api/v1/tokens` with `is_service: true`, its `label` and
  `expires_at: null`, and `DELETE /api/v1/tokens/{id}` revokes it like any other token.
- Tokens it issues through `POST /api/v1/tokens` keep the 31-day cap.
- Notification destinations and git connections belong to the caller. A service user's records
  belong to the service user, and its token has the full-account scope those routes require.

## Classification

Every kind the API exposes is either declarative configuration that an administrator or a
service account sets, or runtime state that the server and its machines produce.

| Kind | Class | Read | Write | Delete |
| --- | --- | --- | --- | --- |
| Users | declarative | `GET /api/v1/users/{id}` | `POST /api/v1/users`, `PUT /api/v1/users/{id}` | none: disable with `enabled: false` |
| OIDC links | declarative | `GET /api/v1/oidc/links?issuer=&subject=` | `PUT /api/v1/oidc/links` | `DELETE /api/v1/oidc/links?issuer=&subject=` |
| Profiles | declarative | `GET /api/v1/profiles/{id}`, `GET /api/v1/admin/profiles` | `PUT /api/v1/profiles/{id}` | `DELETE /api/v1/profiles/{id}` |
| Providers | declarative | `GET /api/v1/providers/{id}`, `GET /api/v1/providers` | `PUT /api/v1/providers/{id}` | `DELETE /api/v1/providers/{id}` |
| Provider accounts | declarative | `GET /api/v1/provider-accounts/{id}`, `GET /api/v1/provider-accounts` | `PUT /api/v1/provider-accounts/{id}` | `DELETE /api/v1/provider-accounts/{id}` |
| Credentials and grants | declarative | `GET /api/v1/credentials/{id}`, `GET /api/v1/credentials/{id}/grants` | `PUT /api/v1/credentials/{id}`, `POST /api/v1/credentials/{id}/grants` | `DELETE /api/v1/credentials/{id}` |
| Teams | declarative | `GET /api/v1/teams/{id}`, `GET /api/v1/teams` | `POST /api/v1/teams`, `PUT /api/v1/teams/{id}` | `DELETE /api/v1/teams/{id}` |
| Service tokens | declarative, seed only | `GET /api/v1/tokens` | seed `[[api_tokens]]` | `DELETE /api/v1/tokens/{id}` (revoke) |
| Skills | declarative | `GET /api/v1/skills/{id}` | `PUT /api/v1/skills/{id}` | `DELETE /api/v1/skills/{id}` |
| Rate cards | declarative | `GET /api/v1/ratecards/{id}` | `PUT /api/v1/ratecards/{id}` | `DELETE /api/v1/ratecards/{id}` |
| MCP servers | declarative | `GET /api/v1/mcp-servers/{id}` | `PUT /api/v1/mcp-servers/{id}`, `POST .../approve` | `DELETE /api/v1/mcp-servers/{id}` (JSON body) |
| Notification destinations | declarative, owned by the caller | `GET /api/v1/notification-destinations/{id}` | `PUT /api/v1/notification-destinations/{id}` | `DELETE /api/v1/notification-destinations/{id}` |
| Notification rules | declarative, the caller's own | `GET /api/v1/me/notifications` | `PUT /api/v1/me/notifications` | none: write an empty list |
| Git connections | declarative | `GET /api/v1/git-connections/{id}` | `PUT /api/v1/git-connections/{id}` | `DELETE /api/v1/git-connections/{id}` |
| Network policies | declarative | `GET /api/v1/network/policies/{id}` | `PUT /api/v1/network/policies/{id}` | `DELETE /api/v1/network/policies/{id}` (JSON body) |
| Network tunnels | declarative | `GET /api/v1/network/tunnels/{id}` | `PUT /api/v1/network/tunnels/{id}` | `DELETE /api/v1/network/tunnels/{id}` (JSON body) |
| Worker templates | declarative (stored); file templates read-only | `GET /api/v1/worker-templates/{id}` | `PUT /api/v1/worker-templates/{id}` | `DELETE /api/v1/worker-templates/{id}` |
| Workspaces | declarative until placed | `GET /api/v1/workspaces/{id}` | `PUT /api/v1/workspaces/{id}` | `DELETE /api/v1/workspaces/{id}` |
| Workflows | declarative, owner only, needs an existing source session | `GET /api/v1/workflows/{id}` | `PUT /api/v1/workflows/{id}`, `PUT .../pause`, `PUT .../archive` | `DELETE /api/v1/workflows/{id}` |
| User preferences | personal UI setting, not managed | `GET /api/v1/me/preferences` | `PUT /api/v1/me/preferences` | |
| Secret providers, file worker templates, file notification destinations, file git connections | server files only | read through their kinds | the operator's files | |
| Assets, agent-tool policy, ACP agent ids | fields of a profile | the profile | the profile | |
| Sessions, events, messages, commands, filesystem requests | runtime | | | |
| Machines, enrollment tokens and approvals | runtime | | | |
| Credential leases, worker leases | runtime | | | |
| Checkpoints, conversations, follow-ups, goals, delegations | runtime | | | |
| Usage records, terminals, attachments, images, previews, editors | runtime | | | |
| API tokens issued over HTTP, browser sessions, push subscriptions | runtime | | | |
| Agent-tool session grants, workflow runs and webhook deliveries, ACP agents a machine reports | runtime | | | |

Secret providers (`MOCHIBA_SECRET_PROVIDERS`) stay in the operator's file: they are the trust
root for reading secrets, so no API token can change them. A stored worker template reuses the
backend of a file template for the same reason ([worker templates](WORKER-TEMPLATES.md#stored-templates)).

## Users

Administrators only.

- `POST /api/v1/users` body `{principal, username, password}`; `password: null` makes a
  password-less account. Answers the user record below. A taken username answers 409
  `{"error": "username is taken"}`; any other conflict, such as a taken id, answers 409
  `{"error": "revision or state conflict"}`.
- `GET /api/v1/users/{id}` answers `{id, revision, principal, username, enabled, has_password}`.
  `id` equals `principal.actor_id`.
- `GET /api/v1/users?username=NAME` answers the same record for that username, or 404. The name
  follows the username rule (1 to 128 letters, digits, `_` and `-`; 400 otherwise). Users are never
  deleted, so a client that disabled an account finds it here and adopts it again.
- `PUT /api/v1/users/{id}` body `{expected_revision, principal, enabled}` answers the same record.
  `username` never changes. `principal` is `{actor_id, is_admin, profiles, targets}`
  (`mochiba_state::Principal`).

## OIDC links

Administrators only. A link maps one `{issuer, subject}` to one user.

- `PUT /api/v1/oidc/links` body `{issuer, subject, user_id}` answers 200 with the same object.
  Repeating an existing link changes nothing and answers 200. A link to another user answers
  409: move a link by deleting it first. Linking a disabled user answers 403.
- `GET /api/v1/oidc/links?issuer=URL&subject=SUB` answers `{issuer, subject, user_id}` or 404.
- `DELETE /api/v1/oidc/links?issuer=URL&subject=SUB` answers 204 or 404.

`issuer` is an HTTPS URL without credentials, query or fragment; `subject` is 1 to 512 bytes.

## Profiles

`value` is `mochiba_state::Profile`. Administrators only.

- `GET /api/v1/profiles/{id}` answers `{revision, value}`.
- `PUT /api/v1/profiles/{id}` answers `{revision, value}`.
- `DELETE /api/v1/profiles/{id}?expected_revision=N` answers 409 while a dependency names it
  ([references](#references)). Allow-lists that name the profile stay in place.

User and token `principal.profiles` grants that name a deleted profile grant nothing.

## Providers

`value` is `mochiba_providers::Provider`. Administrators only.

- `GET /api/v1/providers/{id}` answers `{revision, value}` where `value` also carries the
  server-computed `is_destination_locked`: `true` while an account or credential names the
  provider, which makes `kind`, `endpoint`, `endpoints` and `bedrock` immutable (409).
  Do not send `is_destination_locked` in a `PUT`.
- `PUT /api/v1/providers/{id}` answers the same shape. Model ids are stored without a provider
  prefix.
- `DELETE /api/v1/providers/{id}?expected_revision=N` answers 409 while a provider account or a
  credential's `ai.provider_id` names it, or a live session was launched through it.

## Provider accounts

`value` is `mochiba_providers::ProviderAccount`.

- `GET /api/v1/provider-accounts/{id}` (administrators) answers `{revision, value,
  is_credential_usable}`; `is_credential_usable` is computed by the server.
- `PUT /api/v1/provider-accounts/{id}` answers the same shape. Its owner manages it: an
  administrator for `owner: {type: "server"}`.
- `DELETE /api/v1/provider-accounts/{id}?expected_revision=N` (administrators) answers 409 while
  a live session was launched through the account.

## Credentials

`metadata` is `gatehouse_vault::CredentialMetadata`; grants are `gatehouse_vault::UseGrant`.
The secret value is write-only: no route returns it.

- `PUT /api/v1/credentials/{id}` body `{expected_revision, metadata, source, value}` answers the
  credential record `{revision, version, value_version, value_origin, api_value_version, metadata,
  source}`.
  `value` is the secret; `source` names an external secret provider instead, with an empty
  `value`. This route always writes the value.
- `GET /api/v1/credentials/{id}` and `GET /api/v1/credentials` answer the same record.
- `PUT /api/v1/credentials/{id}/metadata` body `{expected_revision, value: metadata}` changes the
  policy and keeps the secret. `POST /api/v1/credentials/{id}/active` body
  `{expected_revision, value: bool}` turns it on or off.

Three counters move at different times:

| Field | Moves on |
| --- | --- |
| `revision` | Every write: value, metadata, active flag, grant, server refresh |
| `version` | Every value, metadata or active-flag write and every server refresh; not grant writes |
| `value_version` | Only a write of the sealed value: a `PUT /api/v1/credentials/{id}`, a seed write, or a server refresh |
| `api_value_version` | Only a value write through `PUT /api/v1/credentials/{id}` or the seed, which sets it to the new `value_version`; a refresh leaves it |

`value_origin` is `api` when the last value came through `PUT /api/v1/credentials/{id}` or the
seed, and `refresh` when the server rotated it, as it does for a subscription credential's OAuth
file after a session refreshes it. `value_origin` names only the latest write, so a refresh can
hide an earlier replacement. The rule for a client: the value was replaced through the API if
and only if `api_value_version` differs from the one the client's own write returned. A
`value_version` that moved while `api_value_version` did not is a server refresh. No route
returns the value or a digest of it. Records written before these fields existed read
`value_version: 1`, `value_origin: "api"` and `api_value_version: 1`.

Changing a credential never revokes a lease on its own. An unredeemed lease is checked against
the current policy when it is redeemed and then receives the current value. After a full PUT or a
metadata edit, the server ends every running session that the new policy no longer authorizes
and revokes that session's leases. A session that is still authorized keeps the value it already
received until it asks again. A full PUT keeps the grants; a delete drops them, and a credential
created again under the same id starts with none.
- `GET /api/v1/credentials/{id}/grants` answers the grants. `POST /api/v1/credentials/{id}/grants`
  body `{expected_revision, value: grant}` adds or replaces the grant for that subject and
  answers the credential record. Deactivate a grant with `is_active: false`. Every grant write
  advances the credential's revision, so grant writes to one credential are serialized: a
  concurrent write with the same `expected_revision` answers 409; read again and retry.
- `DELETE /api/v1/credentials/{id}?expected_revision=N` (administrators) drops the sealed value
  with the record. It answers 409 while a dependency names it ([references](#references)).
  `allowed_profiles` may name profiles created later.

## Teams

`team` is `gatehouse_vault::Team`. Administrators manage teams; members may read their own.

- `POST /api/v1/teams` body `team` answers `{revision, team}`.
- `GET /api/v1/teams/{id}` answers `{revision, team}`.
- `PUT /api/v1/teams/{id}` body `{expected_revision, value: team}` answers `{revision, team}`.
- `DELETE /api/v1/teams/{id}?expected_revision=N` answers 204 whatever names the team. Credential
  grants and workspace `access.teams` entries stay in place and admit no one until a team with that
  id exists again. Running sessions that relied on the team are re-checked and ended.

## Other kinds

The kinds below keep the response shapes and delete conventions they had before the declarative
routes: MCP server and network deletes take a JSON body `{"expected_revision": N}` and, like
notification-destination and git-connection deletes, answer `200 {"deleted": true}`. To detect
drift, compare the declared `value` with the one a `GET` returns, ignoring the server-computed
fields named for each kind.

### Skills

Value: `SkillDefinition` (`crates/wire/src/skills.rs`): `id`, `name`, `source` (`{type: "inline",
content}`, `{type: "url", url}`, `{type: "git", repository, revision, path}`, `{type: "archive",
url, path}` or `{type: "oci", reference, path}`), `enabled`, `kind`, `placement`, `target`,
`refresh_policy`, `credential_id`, `expected_sha256` and `is_approved`.

| Method and path | Who | Body | Response |
|---|---|---|---|
| `GET /api/v1/skills?after=ID` | any user | | `{items: [{kind, id, revision, value}], next}`, 100 per page |
| `GET /api/v1/skills/{id}` | any user | | `{revision, value}`; `value` is a `CachedSkill` |
| `PUT /api/v1/skills/{id}` | admin | `{expected_revision, value: SkillDefinition}` | `{applied: true, revision, skill: CachedSkill}` |
| `DELETE /api/v1/skills/{id}?expected_revision=N` | admin | | `204`; `409` while a profile's `skill_ids` names it |

A `CachedSkill` is `{definition, content, files, file_digests, sha256, fetched_at,
last_fetch_status, ...}`. Compare only `value.definition` with the declared definition: the rest
is fetched content. A PUT fetches a remote source before it saves and fails, writing nothing, when the
source cannot be fetched or is refused. Deleting a skill keeps its content-addressed blobs for other skills.

### Rate cards

Value: `{revision, unit, rates: [{category, micro_units_per_token}]}`
(`crates/orch-usage/src/pricing.rs`). The value's own `revision` is a label such as
`standard-v1`, not the record revision.

| Method and path | Who | Body | Response |
|---|---|---|---|
| `GET /api/v1/ratecards` | any user | | `[{kind, id, revision, value}]` |
| `GET /api/v1/ratecards/{id}` | admin | | `{revision, value}` |
| `PUT /api/v1/ratecards/{id}` | admin | `{expected_revision, value}` | `{kind, id, revision, value}` |
| `DELETE /api/v1/ratecards/{id}?expected_revision=N` | admin | | `204` |

Usage summaries and reports name a card per request (`?ratecard=ID`), so nothing stored refers to
one and a delete is never refused as referenced. Every replaced or deleted revision is kept under
`ratecard_versions`.

### Workflows

Value: `WorkflowDefinition` (`crates/wire-workflows/src/definition.rs`): `name`,
`source_session`, `target` (`{type: "thread"}`, `{type: "fresh_session"}` or `{type:
"worker_template", template_id}`), `steps` and `schedule`. A workflow belongs to the user who
saves it, and only that user reads, changes or deletes it; an administrator has no access to
another user's workflows. `source_session` names an existing session the owner can use, so a
workflow can only be declared once that session exists.

| Method and path | Body | Response |
|---|---|---|
| `GET /api/v1/workflows?after=ID&archived=BOOL` | | `{items: [Workflow], next}` |
| `GET /api/v1/workflows/{id}` | | `Workflow` |
| `PUT /api/v1/workflows/{id}` | `{revision, definition}` | `Workflow` |
| `DELETE /api/v1/workflows/{id}?expected_revision=N` | | `204`; `409` while a run is queued or active |

`{id}` is a UUID the client chooses. The write body names the expected revision `revision`
(`null` to create). `Workflow` is `{id, revision, definition, is_archived, is_paused, next_at,
active_run, has_webhook}`; all but `definition` are server-computed. A PUT with an unchanged
definition returns the stored workflow without a new revision. A delete removes the schedule and
the webhook with its secret. Run history stays in storage and shows again only if the owner
creates a workflow with the same id. Pause and archive are separate routes
([workflows](WORKFLOWS.md)).

### MCP servers

Value: `ExternalMcpServer` (`crates/wire/src/mcp_servers/types.rs`): `id`, `name`,
`description`, `transport` (`{type: "stdio", command, args}`, `{type: "streamable_http", url}` or
`{type: "sse", url}`), `env_credentials` (`[{env_name, credential_id}]`), `header_credentials`
(`[{header_name, credential_id, value_prefix}]`), `enabled`, `approved`, `allowed_tools`,
`denied_tools` and `timeout_seconds`.

| Method and path | Who | Body | Response |
|---|---|---|---|
| `GET /api/v1/mcp-servers` | any user; non-admins see servers their profiles allow | | `[{revision, value}]` |
| `GET /api/v1/mcp-servers/{id}` | as above | | `{revision, value}` |
| `PUT /api/v1/mcp-servers/{id}` | admin | `{expected_revision, value}` | `{revision, value}` |
| `POST /api/v1/mcp-servers/{id}/approve` | admin | `{expected_revision, approved}` | `{revision, value}` |
| `DELETE /api/v1/mcp-servers/{id}` | admin | `{"expected_revision": N}` | `200 {"deleted": true}`; `409` while a profile's `allowed_mcp_server_ids` names it |

`approved` is server-computed: a PUT ignores it, a new server starts unapproved, and a change to
`transport`, either credential list or a wider tool filter clears it. Only the approve route sets
it, and it writes a new revision. Credentials are referenced by id; secret values never appear.
A `stdio` transport runs a command on the worker, which is why every write is admin-only.

### Notification destinations

Value: `NotificationDestinationInput` (`crates/wire/src/notification_destinations.rs`): `id`,
`label`, `kind` (`ntfy` or `webhook`), `url`, `shared`, `users`, `enabled`, `credential_id`,
`auth_mode` (`{type: "none"}`, `{type: "bearer"}`, `{type: "custom_header", header}` or `{type:
"hmac_sha256", header}`) and `default_headers`. Every route needs a full-account credential: a
token whose profiles and targets cover the account's own, or an administrator's.

| Method and path | Who | Body | Response |
|---|---|---|---|
| `GET /api/v1/notification-destinations` | full-account caller | | `[NotificationDestinationRecord]` |
| `GET /api/v1/notification-destinations/{id}` | a user it is visible to | | `NotificationDestinationRecord` |
| `PUT /api/v1/notification-destinations/{id}` | admin, or the owner of a private destination | `{expected_revision, value}` | `NotificationDestinationRecord` |
| `DELETE /api/v1/notification-destinations/{id}?expected_revision=N` | as PUT | | `200 {"deleted": true}` |

The record is the input plus server-computed `owner_id` (the creating user), `revision`,
`source` (`dynamic` or `static`), `read_only` and `has_credential`. Entries from the server's
notification file are `static`, `read_only` and refuse writes and deletes with `403`; their URL
path is masked for non-admins. `owner_id` is `null` for a shared destination. Whenever a caller
cannot manage a destination, the record reads `read_only: true` and is redacted: the URL path is
masked and `users`, `credential_id` and `default_headers` are empty. A client that compares for
drift must read as a manager. Users subscribe through their own rules (`PUT
/api/v1/me/notifications`); a rule naming a deleted or disabled destination stops delivering and
stays in the user's settings until the user edits them, so a delete is not refused for rules.

### Git connections

Value: `GitConnectionInput` (`crates/wire/src/git_connections.rs`): `id`, `label`, `kind`,
`repository`, `api`, `actor` (the user the connection acts for), `profile`, `permissions`,
`api_credential_id`, `push_credential_id`, `push_username`, `api_username`, `reviewer_id` and
`enabled`.

| Method and path | Who | Body | Response |
|---|---|---|---|
| `GET /api/v1/git-connections` | admin sees all, a user sees connections whose `actor` is the user | | `[GitConnectionRecord]` |
| `GET /api/v1/git-connections/{id}` | as above; others get `404` | | `GitConnectionRecord` |
| `PUT /api/v1/git-connections/{id}` | admin, or the user named as `actor` | `{expected_revision, value}` | `GitConnectionRecord` |
| `DELETE /api/v1/git-connections/{id}?expected_revision=N` | as PUT | | `200 {"deleted": true}` |

The record is the input plus server-computed `revision`, `source`, `read_only`,
`has_api_credential` and `has_push_credential`. A connection belongs to its `actor`.
Credentials are referenced by id. Static
connections from the server's configuration are read-only: PUT and DELETE answer `403`. A
connection is looked up by actor, profile and repository when a workspace is cloned or a session
publishes, so nothing stored names a connection id and a delete is never refused as referenced.

### Network policies and tunnels

Values: `NetworkPolicyDefinition` and `TunnelDefinition` (`crates/wire/src/network/catalog.rs`).
A tunnel is `{id, label, enabled, host, port, protocol, route, policy_id, policy_revision,
allowed_profiles}`.

| Method and path | Who | Body | Response |
|---|---|---|---|
| `GET /api/v1/network/policies`, `GET /api/v1/network/tunnels` | any user; non-admins see what their profiles use | | `[{revision, value}]` |
| `GET /api/v1/network/policies/{id}`, `GET /api/v1/network/tunnels/{id}` | as above | | `{revision, value}` |
| `PUT /api/v1/network/policies/{id}`, `PUT /api/v1/network/tunnels/{id}` | admin | `{expected_revision, value}` | `{revision, value}` |
| `DELETE /api/v1/network/policies/{id}`, `DELETE /api/v1/network/tunnels/{id}` | admin | `{"expected_revision": N}` | `200 {"deleted": true}` |

A policy delete answers `409` while a profile's `runtime.network` or a tunnel's `policy_id`
names it; a tunnel delete answers `409` while a profile's `tunnel_ids` names it. A tunnel's
destination cannot change while a profile names it. Both values carry no server-computed fields.

A tunnel pins `policy_revision`, and a profile pins its policy revision in `runtime.network`.
Both must equal the policy's current revision, so updating a policy leaves its tunnels and
profiles pinned to the old revision. A tunnel's `policy_revision` counts as part of its
destination, so it cannot move while a profile names the tunnel (409). To move a policy that a
tunnel uses:

1. `PUT` the policy, which gives revision `R`.
2. `PUT` each profile that names the tunnel without it, pinned to `R`.
3. `PUT` the tunnel with `policy_revision: R`.
4. `PUT` the profiles with the tunnel again.

### Worker templates

[Worker templates](WORKER-TEMPLATES.md#stored-templates) documents the stored templates:
`GET`, `PUT` and `DELETE /api/v1/worker-templates/{id}`, administrators only, with the value,
the server-computed `summary` and the reference rules. Templates from the server's file are
read-only (403 on write or delete). A stored template whose base is gone from the file still
answers `GET` with its value and revision, `is_base_available: false` and `summary: null`, and
it can be deleted at that revision.

### Workspaces

Value: `Workspace` (`crates/workspace/src/model.rs`). Its owner or an administrator manages it.

| Method and path | Body | Response |
|---|---|---|
| `GET /api/v1/workspaces/{id}` | | `{revision, value}` |
| `PUT /api/v1/workspaces/{id}` | `{expected_revision, value}` | `{revision, value}` |
| `DELETE /api/v1/workspaces/{id}?expected_revision=N` | | `204` |

`source`, `placement` and `durability` cannot change once created (409), and `owner_id` never
changes (403). A delete answers 409 once the workspace is placed on a machine or is the parent of
a worktree: its data lives on that machine and the API does not remove it.

### Notification rules

`GET /api/v1/me/notifications` answers `{revision, destinations, rules}` for the caller, and
`PUT /api/v1/me/notifications` with `{expected_revision, value: [rule]}` replaces the caller's
rules (at most 8, one per destination). A service account manages only its own rules.
