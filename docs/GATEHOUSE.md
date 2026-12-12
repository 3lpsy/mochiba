# Gatehouse server and orchestrator

`gatehouse server run` runs the control API (`gatehouse server dev` is local development). `gatehouse orchestrator` runs the same
orchestrator CLI as `mochiba-orch`. Both are built by `cargo build --locked
--workspace` through the configured dependency proxy. The backend stores versioned
documents through SeaORM migrations, on SQLite or PostgreSQL. Tests and
the development stack run on SQLite; PostgreSQL has no CI coverage yet.

## Server setup

Provide a database URL file, an initial administrator UUIDv7, a random bootstrap
API token of 32–256 characters, and a server TLS certificate/key. Keep secret files
private to the service account. `gatehouse new-id` generates a UUIDv7.
Create the data directory with mode 0700 first.
The server's client-identity CA is distinct from its externally trusted TLS
certificate. Clients need the trust chain for that external server certificate.

```sh
gatehouse server run \
  --database-url-file /private/database-url \
  --data-dir /private/gatehouse \
  --bootstrap-actor ADMIN_UUID_V7 \
  --bootstrap-token-file /private/bootstrap-token \
  --tls-certificate /private/server.pem \
  --tls-private-key /private/server.key
```

HTTP defaults to loopback `127.0.0.1:8080` and rejects non-loopback bindings. Put a
TLS ingress in front of it. The separate gRPC listener defaults to `0.0.0.0:8443`
and terminates TLS itself. `Enroll` allows server-authenticated TLS; `Connect`,
`Renew`, and `Redeem` require an authenticated, currently authorized client identity.
`GET /health` reports that the HTTP service is responding and `GET /ready` that the
database answers; both need no credentials and include the server version.
[Deployment](DEPLOYMENT.md) covers a production install.

Every `server run` flag has an environment form, and a flag wins over its variable.
Secrets are only ever named by file.

| Flag | Variable |
| --- | --- |
| `--database-url-file` | `GATEHOUSE_DATABASE_URL_FILE` |
| `--db-wal` | `GATEHOUSE_DB_WAL` |
| `--data-dir` | `GATEHOUSE_DATA_DIR` |
| `--backup-enabled`, `--backup-interval-secs` | `GATEHOUSE_BACKUP_ENABLED`, `GATEHOUSE_BACKUP_INTERVAL_SECS` |
| `--bootstrap-actor` | `GATEHOUSE_BOOTSTRAP_ACTOR` |
| `--bootstrap-token-file` | `GATEHOUSE_BOOTSTRAP_TOKEN_FILE` |
| `--tls-certificate`, `--tls-private-key` | `GATEHOUSE_TLS_CERTIFICATE`, `GATEHOUSE_TLS_PRIVATE_KEY` |
| `--http-address`, `--grpc-address` | `GATEHOUSE_HTTP_ADDRESS`, `GATEHOUSE_GRPC_ADDRESS` |
| `--public-dir` | `GATEHOUSE_PUBLIC_DIR` |
| `--browser-origin` | `GATEHOUSE_BROWSER_ORIGIN` |
| `--editor-address`, `--editor-origin` | `GATEHOUSE_EDITOR_ADDRESS`, `GATEHOUSE_EDITOR_ORIGIN` |
| `--preview-address`, `--preview-origin` | `GATEHOUSE_PREVIEW_ADDRESS`, `GATEHOUSE_PREVIEW_ORIGIN` |
| `--local-login` | `GATEHOUSE_LOCAL_LOGIN` |
| `--oidc-issuer`, `--oidc-client-id`, `--oidc-redirect-url` | `GATEHOUSE_OIDC_ISSUER`, `GATEHOUSE_OIDC_CLIENT_ID`, `GATEHOUSE_OIDC_REDIRECT_URL` |
| `--oidc-client-secret-file` | `GATEHOUSE_OIDC_CLIENT_SECRET_FILE` |
| `--oidc-ca-file` | `GATEHOUSE_OIDC_CA_FILE` |
| `--worker-templates` | `GATEHOUSE_WORKER_TEMPLATES` |
| `--seed-file` | `GATEHOUSE_SEED_FILE` |

`--db-wal true` runs a SQLite database in WAL mode, and `--backup-enabled true` keeps a
consistent copy of it at `data-dir/backups/gatehouse.db`. Both are off by default; see
[Deployment](DEPLOYMENT.md).

`--seed-file` applies a deployment's first records at every start: the administrator's OIDC
identity, profiles, providers, credentials and accounts. See [Seeding](SEEDING.md).

On an empty user store, startup inserts the administrator and a hashed bootstrap
API token that expires after 24 hours. Restart does not restore expired tokens or
revoked rights. Use it to create durable accounts and suitably scoped API tokens
before it expires. The CLI still requires the bootstrap file on subsequent starts.
Machine enrollment tokens are separate, expire after ten minutes, and bind a
machine name and enabled profile.

Back up the database together with `data-dir/identity/authority.pem` and
`data-dir/vault.key`. The authority bundle contains the CA private key; the vault
key protects database credential values with authenticated encryption. Losing or
replacing these files cannot be repaired by replaying configuration. Identity
lock files and private permissions protect local access, not remote backups.

## Authentication and authorization

HTTP API calls use `Authorization: Bearer TOKEN`. Local login accepts credentials
at `POST /api/v1/login`; administrators create accounts through `POST
/api/v1/users`. API token issuance and revocation use `POST /api/v1/tokens` and
`DELETE /api/v1/tokens/{id}`. `GET /api/v1/tokens?limit=50&after=CURSOR`
returns the caller's API-token metadata and an optional next cursor. The maximum
page size is 100. It excludes bootstrap and browser-login tokens, and never returns
secret values. Tokens issued before the API-token index was introduced remain usable
but are not listed. Settings provides profile/target scoping, expiry of 1–31 days,
one-time secret display, and revocation. Token rights remain limited by the current
account's rights. Administrators read account metadata and update grants or disable accounts
with `GET`/`PUT /api/v1/users/{id}`; updates require `expected_revision`,
`principal`, and `enabled`. `POST /api/v1/users/{id}/password` accepts
`new_password` (12–1024 bytes) and optional `current_password`. Changing your own
password always requires the current password, including for administrators.
Administrators may reset another user's password without it. Each change advances
the account's authentication epoch, invalidating its existing API and browser tokens.
Older documents default to epoch zero; no physical schema migration is required.
Settings provides personal changes and a separate reset action in the user editor.
Password hashes are never returned. Account request types live in `mochiba-accounts`. Shared client and server types live in
`mochiba-wire`. Identifiers are UUIDv7 where those types require it.

Optional OIDC uses `--oidc-issuer`, `--oidc-client-id`, `--oidc-redirect-url`,
`--oidc-client-secret-file` for a confidential client, and `--oidc-ca-file` when the issuer
uses a private CA. Configure the callback URL
as the public HTTPS `/api/v1/oidc/callback` endpoint. `GET /api/v1/oidc/start` starts
the browser flow. Administrators must explicitly link an issuer/subject to an
existing enabled account using `PUT /api/v1/oidc/links` (read and remove a link with `GET` and
`DELETE` on the same path), or a [seed file](SEEDING.md) links the bootstrap administrator at
start. Email claims do not link
accounts automatically, and provider claims never grant administrator rights.
`--local-login false` disables password login while leaving API tokens and OIDC
available. Create an OIDC-only account with `password: null`.
The callback installs an HttpOnly browser session cookie and redirects to `/`.
Browser session rights are checked against the current account on every request.

Profiles define harnesses, execution target, workspace roots, runtime constraints,
capacity, assets, approval policies, and allowed session actions. Administrators
apply `PUT /api/v1/profiles/{id}` with `{expected_revision, value}`. A null expected
revision creates a profile; updates require its current revision. The answer and
`GET /api/v1/profiles/{id}` are `{revision, value}`. [Declarative configuration](DECLARATIVE-API.md)
lists every configuration kind with its read, write and delete routes. Session admission
checks the caller's profile/target rights and the machine's capabilities, followed
by the orchestrator's local policy. Non-administrators need an explicit target
grant (`local`, `docker`, `podman`, `firemage`, `kubernetes`, `libvirt`, `firecracker`, or `bwrap`) as well as a profile grant. Session reads and commands require the owner, including when the caller is an
administrator.

## Browser sessions and catalogs

The browser uses `POST /api/v1/browser/login` with `{username,password}` and keeps
its one-hour authentication token in an HttpOnly, SameSite=Strict cookie. API
bearer clients keep using their existing endpoints. `GET /api/v1/browser/me`
returns `{principal,csrf_token}` without exposing the authentication token.
Cookie-authenticated mutations require `X-CSRF-Token` and an `Origin` matching
the configured browser origin. `POST /api/v1/browser/logout` revokes the token and
clears the cookie. Disabling an account also invalidates existing browser access.
`GET /api/v1/browser/config` reports `{local_login,oidc}` for the login screen.

The server library's `with_browser_origin` pins the public origin and cookie
security. HTTPS uses Secure cookies; HTTP is accepted only for explicit loopback
development origins. Without an explicit origin, validation uses the request Host
and permits HTTP only for loopback names. Proxies must preserve the public Host.

`GET /api/v1/catalog/{sessions,profiles,machines}?after=ID` returns `{items,next}`.
Each item has `{id,revision,value}`. Sessions contain only the caller's own safe
metadata, even for administrators. Profiles and machines are filtered through
current profile and execution-target rights. A page can be empty while `next` is
present because filtering occurs after each bounded database page.

`PATCH /api/v1/sessions/{id}/metadata` accepts
`{expected_revision,title,archived}` for the owner. Titles are limited to 200 bytes
and cannot contain control characters. Revision zero creates metadata; later
updates require the current metadata revision returned by the session catalog.
Archiving changes presentation metadata and does not terminate the harness.

## Enrolling a machine

An administrator calls `POST /api/v1/enrollment-tokens` with `machine_name`,
`profile_id`, and `requires_approval`, then delivers the returned token in a private
file. From the orchestrator host:

```sh
gatehouse orchestrator enroll \
  --endpoint https://control.example:8443 \
  --server-ca /private/server-ca.pem \
  --bootstrap-token-file /private/enrollment-token \
  --machine-name worker-1 \
  --identity-dir /private/worker-identity

gatehouse orchestrator daemon --identity-dir /private/worker-identity
```

Enrollment generates the key locally and persists the CSR before requesting
approval. A timeout leaves that request available for an identical retry. An
administrator approves pending requests at `POST /api/v1/enrollments/{id}/approve`.
The gRPC success state is `approved`. The installed certificate binds the machine
UUID and profile in its SAN; installation verifies the chain, validity, and key.
The bootstrap token file is retained and never copied into identity metadata.

The daemon renews its 24-hour certificate five minutes before expiry. Renewal
reuses the CSR and coordinates connection changes with credential redemption.
The server retains a bounded exact-retry receipt for response loss. Exhausting the
receipt window or prior certificate validity requires enrollment again. `POST
/api/v1/machines/{id}/revoke` prevents further authorized use.

## Session and credential APIs

| Route | Behavior |
|---|---|
| `POST /api/v1/machines/{id}/sessions` | Admit a start envelope and queue an authorized assignment |
| `POST /api/v1/machines/{id}/sessions-with-credentials` | Admit an envelope plus scoped credential references |
| `GET /api/v1/sessions/{id}` | Read owner-authorized session state |
| `GET /api/v1/sessions/{id}/events?after=SEQUENCE` | Read persisted session events |
| `POST /api/v1/sessions/{id}/commands` | Queue an owner-authorized command with its required action grant |
| `POST /api/v1/sessions/{id}/filesystem` | Queue a separately authorized filesystem request |
| `GET /api/v1/sessions/{id}/filesystem/{request}` | Poll the bounded filesystem result |
| `GET /api/v1/sessions/{id}/usage` | Read usage observations and a continuation cursor |
| `GET /api/v1/sessions/{id}/usage/summary` | Read token totals and optional internal rate-card estimates |
| `GET /api/v1/ratecards`, `PUT /api/v1/ratecards/{id}` | List rate cards or save a versioned administrator-managed card |
| `POST /api/v1/teams`, `GET`/`PUT`/`DELETE /api/v1/teams/{id}` | Create, read, update or delete teams ([reference](DECLARATIVE-API.md#teams)) |
| `PUT /api/v1/teams/{id}/members` | Update team membership |
| `PUT /api/v1/credentials/{id}` | Store an encrypted credential version |
| `DELETE /api/v1/credentials/{id}?expected_revision=N` | Delete an unreferenced credential and its sealed value |
| `GET /api/v1/credentials/{id}/grants`, `POST /api/v1/credentials/{id}/grants` | List authorized grant metadata or update user/team use grants |
| `POST /api/v1/credentials/{id}/active` | Change credential availability |
| `GET /api/v1/credentials` | List visible credential metadata without values |

Machine assignments contain lease references. The enrolled daemon redeems them
over mTLS when launching a harness. Redemption checks the current machine,
credential version, grant, membership, purpose, recipient, session, profile, and
expiry. Engine registry credentials stay outside harness environments. Skills,
commands, and plugins use verified asset manifests; secret values do not belong
in those manifests. Supply the Vault role and path settings required by the deployment.

## Declarative configuration

[Declarative configuration](DECLARATIVE-API.md) is the reference for every configuration kind:
its routes, bodies, responses, status codes, reference rules and server-computed fields.

## GitOps and operational limits

The gateway can reserve and release orchestrators on demand using a configured
[worker template](WORKER-TEMPLATES.md). External controllers can also apply versioned
profiles and enroll their own machines. Both paths use the same mTLS enrollment and profile checks.

The private orchestrator control spool replays committed events and records
uncertain assignments. A new runtime epoch lets Gatehouse reconcile prior session
records; it does not reattach to native processes. Usage endpoints report observed
tokens, not a reconciled provider invoice. Session runtime drivers cover `local`,
`docker`, `podman`, `firemage`, `kubernetes`, `libvirt`, `firecracker`, and `bwrap`, and
on-demand orchestrator templates support `kubernetes`, `docker`, `podman`, `libvirt`,
`firecracker`, `firemage`, `ssh`, `external`, `aws_ec2`, and `boat`. Budget enforcement, independent account polling, packet-level host
enforcement, and rootless or remote container qualification remain separate work.
Localhost and mocked tests do not establish production deployment or isolation
conformance.

## Hosted editor listener

To enable the browser IDE on `gatehouse server run`, set `--browser-origin` and add
`--editor-address 127.0.0.1:8081 --editor-origin https://editor.example.invalid`.
Route the editor hostname to that listener, preserving HTTP/WebSocket upgrades.
The editor origin must differ from the application origin. Omitting both editor
arguments leaves the listener disabled. See [workspace editor](WORKSPACE-EDITOR.md)
for worker installation, grants, and supported execution targets.

## Hosted preview listener

To enable the authenticated browser preview tab on `gatehouse server run`, set
`--browser-origin` and add
`--preview-address 127.0.0.1:8082 --preview-origin https://preview.example.invalid`.
Route the preview hostname to that listener, preserving HTTP/WebSocket upgrades.
`browser_origin`, `editor_origin`, and `preview_origin` must be pairwise distinct.
Omitting both preview arguments leaves the preview listener disabled. See [Web UI](WEBUI.md)
for worker `ServiceTunnels` enablement and preview isolation boundaries.
