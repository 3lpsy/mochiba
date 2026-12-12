# Deploying the server

A production install is one `gatehouse server run` process, a SQLite database file, a TLS front
for the browser and a directly exposed gRPC port for workers. Names here use
`example.invalid`. The [server reference](GATEHOUSE.md) lists every flag and its environment
variable.

## Inputs

| Input | Flag | Notes |
| --- | --- | --- |
| Database URL | `--database-url-file` | A file holding one `sqlite:` or `postgres://` URL. |
| Data directory | `--data-dir` | Absolute, mode 0700, owned by the server's user. |
| Administrator id | `--bootstrap-actor` | A UUIDv7 from `gatehouse new-id`. Keep it stable. |
| Bootstrap token | `--bootstrap-token-file` | 32 to 256 random characters. The server reads it at every start. |
| gRPC certificate | `--tls-certificate`, `--tls-private-key` | PEM, read once at start. Restart after renewal. |
| Web bundle | `--public-dir` | The built UI directory with `index.html`. |
| Public origin | `--browser-origin` | `https://gatehouse.example.invalid`, no path. |

Every secret is a file. No flag or variable takes a secret value. The one token passed by
variable, `GATEHOUSE_RUM_CLIENT_TOKEN`, is a public browser ingestion token.

The server runs as an unprivileged user and writes only to the data directory and `TMPDIR`,
so a read-only root filesystem works. It runs no external program unless a forge connection,
workspace Git origin, secret provider or libvirt worker template is configured.

## Listeners

- HTTP binds loopback only (`127.0.0.1:8080` by default) and speaks plain HTTP. A TLS front in
  the same network namespace, such as a sidecar, serves the browser. The front must pass the
  `Origin` header and WebSocket upgrades through. It needs no `X-Forwarded-*` header. The server
  never reads the client address.
- gRPC binds `0.0.0.0:8443` and terminates TLS itself with the certificate above. Workers
  authenticate with client certificates from the server's own CA, so expose this port as plain
  TCP. A front that terminates TLS here drops the client certificate.
- `GET /health` answers without touching the database, for liveness. `GET /ready` answers 200
  only while the database responds and 503 otherwise. Both need no credentials and report the
  server version. The listeners open after migrations, so neither answers before the schema is
  current. Probe them through the front, since the HTTP listener is not reachable from outside
  the pod.

The server stops on SIGTERM. It stops accepting, drains requests for up to ten seconds and then
flushes trace export.

## Database

SQLite is the tested default: every test and the development stack run on it. The URL file
holds `sqlite:///ABSOLUTE/PATH/gatehouse.db?mode=rwc`, and keeping the file inside the data
directory gives it the same owner, mode and backup. The server creates the file and migrates it
at every start. One file serves one server process, so run one replica and stop the old process
before the new one starts.

| Flag | Variable | Default | |
| --- | --- | --- | --- |
| `--db-wal` | `GATEHOUSE_DB_WAL` | `false` | Run the SQLite file in WAL mode instead of on its rollback journal. |

By default the server uses SQLite's rollback journal and one connection with a two-second busy
timeout: every request queues on that connection. With `--db-wal true` it uses WAL and four
connections, so reads proceed while a write commits. Durability is the same in both modes
(`synchronous=FULL`). WAL needs a local filesystem, keeps `gatehouse.db-wal` and
`gatehouse.db-shm` beside the database, and is stored in the file, so the server sets the mode
at every start and turning the option off converts the file back. PostgreSQL refuses the option.

PostgreSQL is supported but CI does not cover it yet (issue #76). The URL file holds
`postgres://USER:PASSWORD@HOST:5432/DATABASE`, with the password percent-encoded. The driver
verifies the server certificate only when the URL says so: add `?sslmode=verify-full` and, for
a private CA, `&sslrootcert=/path/ca.pem`. Migrations need the right to create tables in the
schema, the server keeps up to ten connections, and the schema uses JSONB and no extensions.
Check a PostgreSQL major version before relying on it.

## Data directory and backups

Back up the database together with two files. Configuration cannot rebuild them.

A file backup of a live SQLite database can catch it mid-write. It is only whole with its side
files from the same moment: `gatehouse.db-journal`, or under WAL `gatehouse.db-wal` and
`gatehouse.db-shm`. Let the server write a copy that is always whole instead:

| Flag | Variable | Default | |
| --- | --- | --- | --- |
| `--backup-enabled` | `GATEHOUSE_BACKUP_ENABLED` | `false` | Keep a consistent copy of the SQLite database. |
| `--backup-interval-secs` | `GATEHOUSE_BACKUP_INTERVAL_SECS` | `86400` | Seconds between copies, 60 to 2592000. |

The copy is `backups/gatehouse.db` in the data directory: one file, built from a single read
snapshot under a hidden name and renamed when complete, mode 0600 in a 0700 directory. It needs
as much free space as the database. The first copy is written at start unless the one on disk
is newer than the interval; a failed copy is logged and tried again after five minutes. Under
the rollback journal, requests wait while a copy is written, so use WAL with a large database.
PostgreSQL refuses the option; use its own tools.

A host backup then needs `backups/gatehouse.db` and the two files below, and may skip the live
`gatehouse.db*`. To restore, stop the server, put the copy at the database path, delete any
`gatehouse.db-wal`, `gatehouse.db-shm` and `gatehouse.db-journal` beside it, and start.

| Path | Holds | Loss |
| --- | --- | --- |
| `identity/authority.pem` | The CA key that signs worker identities. | Every worker must enroll again. |
| `vault.key` | The key that encrypts credential values in the database. | Stored credentials cannot be decrypted and the server refuses to start. |

`identity/authority.lock` and `workspace-artifacts-v1-*` are rebuilt at start and need no backup.

The server refuses a data directory that others can reach. The directory must be mode 0700 and
owned by the server's user, and no parent directory may be writable by group or others unless
it is sticky. A volume mounted group-writable fails this check, so point `--data-dir` at a
volume whose root the server's user owns with mode 0700. One data directory serves one server
process.

The files inside are checked the same way at every start. On Kubernetes, do not set the pod's
`fsGroup` when the volume type applies it: the kubelet then gives the group access to every file
at each mount, the first start succeeds on the empty volume and every later one is refused.

## Signing in

On an empty database the server creates the administrator `--bootstrap-actor` names and a
bootstrap API token valid for 24 hours. That account has no password.

For OIDC, set `--oidc-issuer`, `--oidc-client-id`, `--oidc-redirect-url`,
`--oidc-client-secret-file` for a confidential client, and `--oidc-ca-file`
(`GATEHOUSE_OIDC_CA_FILE`) if the issuer uses a private CA. The redirect URL is
`https://gatehouse.example.invalid/api/v1/oidc/callback`. The server requests the `openid` and
`email` scopes with PKCE. It reads the issuer's discovery document at start and exits if it
cannot. Without `--oidc-ca-file`, the issuer needs a certificate from a public CA; with it, the
file must be a regular PEM bundle of up to 16 public certificates (at most 64 KiB). Sign-in state
lives in memory, so run one replica.

With `--local-login false` the only way in is an identity linked to an account. A
[seed file](SEEDING.md) links the administrator's issuer and subject at start, so the first
sign-in works without an API call. The same file declares profiles, providers, credentials and
accounts.

## Troubleshooting

A start that fails logs one `server start failed` line at ERROR with `step` and `error`, then
`process failed`. The steps, in order: `configuration`, `identity authority`, `database connect`,
`migrations`, `vault key`, `secret providers`, `notifications`, `voice`, `browser telemetry`,
`forge connections`, `workspace git origins`, `browser origin`, `editor origin`,
`worker templates`, `OIDC discovery`, `bootstrap`, `seed`, `machine TLS`.

- `identity authority` and `vault key` name the path and the check that refused it: not a
  directory, not a regular file, `mode 2770 has the refused bits 0020`, `owned by uid 0, the
  server runs as uid 1000`, a hard link count, `lock is held by another process` (a second server
  on the same data directory), `missing`, or the I/O error kind. `vault key` also reports a key
  that does not match the fingerprint in the database.
- `database connect` and `migrations` give the driver's error class and message. The database
  URL and any credential in it are removed.
- `OIDC discovery` gives the request error, the HTTP status, where the discovery document failed
  to parse, which configured or discovered URL is not acceptable, or why `--oidc-ca-file` was
  rejected.

A refused sign-in answers 401 `authentication required` whatever the cause. The server logs one
`OIDC sign-in refused` line at WARN with `reason` and `detail`:

| `reason` | Meaning |
| --- | --- |
| `state_cookie_missing` | The callback carried no state cookie, or more than one. |
| `state_unknown` | No sign-in is pending for the state: it was used, expired or predates a restart. |
| `state_cookie_mismatch` | The state cookie belongs to another sign-in. |
| `state_expired` | The sign-in took more than ten minutes. |
| `authorization_code_malformed` | The code is empty, oversized or has control characters. |
| `provider_binding_mismatch` | The sign-in started against another provider configuration. |
| `provider_unavailable` | The signing keys or the token endpoint could not be reached. |
| `provider_request_invalid` | The provider's metadata gave no usable token endpoint. |
| `token_exchange_failed` | The provider refused the code; `detail` has its OAuth error and description. |
| `id_token_missing` | The token response had no ID token. |
| `id_token_rejected` | The verifier's reason: issuer, audience, nonce, expiry or signature. |
| `authorized_party_mismatch` | `azp` is not this client, or is absent beside several audiences. |
| `access_token_hash_mismatch` | `at_hash` does not match the access token. |
| `subject_malformed` | The subject is empty, oversized or has control characters. |
| `subject_not_linked` | No account is linked; `detail` has the issuer and subject to link. |
| `link_lookup_failed`, `user_lookup_failed` | The store could not be read. |
| `user_disabled` | The linked account is disabled. |

Neither line carries an authorization code, a token, a secret, a cookie or file contents.

## Logs, traces and browser telemetry

[Service logs](LOGGING.md) has every setting.

- Logs go to stdout. `GATEHOUSE_LOG_FORMAT=json` writes one JSON object per line and
  `GATEHOUSE_LOG` sets the filter.
- `GATEHOUSE_TRACING_ENABLED=true` with `GATEHOUSE_TRACING_ENDPOINT` exports OTLP over HTTP
  protobuf to the full HTTPS URL given. `GATEHOUSE_TRACING_HEADERS_FILE` names a JSON object of
  header names to values. The file must not be readable by others, so mount it with mode 0440
  or stricter. `GATEHOUSE_TRACING_CA_FILE` adds a private CA. `GATEHOUSE_TRACING_SAMPLE_RATE`
  (default `0.1`), `GATEHOUSE_TRACING_SERVICE_NAME` (`gatehouse`) and
  `GATEHOUSE_TRACING_ENVIRONMENT` (`production`) complete the set; orchestrators read the same
  names with the `ORCH_` prefix.
- Browser telemetry is off unless `GATEHOUSE_RUM_ENABLED=true` is set at run time, with
  `GATEHOUSE_RUM_ORGANIZATION` and `GATEHOUSE_RUM_CLIENT_TOKEN`. With `GATEHOUSE_RUM_SITE` set,
  the browser posts to `https://SITE/rum/v1/ORGANIZATION/...`. Without it the browser posts to
  the same path on the server's own origin, and the front must route `/rum/` to the collector.
  The server does not relay it.

## Upgrades

Start the new version on the same database and data directory. It migrates the schema before
listening and applies the seed file again. Migrations only move forward, so restore the
database backup to go back a version. Workers reconnect on their own, and browser sessions
survive a restart.

0.5.0 renames the trace settings: every `GATEHOUSE_TRACE_*` setting is now
`GATEHOUSE_TRACING_*` and every `ORCH_TRACE_*` setting is now `ORCH_TRACING_*` (`ENABLED`,
`ENDPOINT`, `HEADERS_FILE`, `CA_FILE`, `SAMPLE_RATE`, `SERVICE_NAME`, `ENVIRONMENT`). The old
names are not read and nothing warns about them: a deployment that keeps them silently runs
with tracing off. Rename them before or with the upgrade.

0.5.0 cannot open a credential that an earlier version stored, so on such a database it stops
at the seed with `credential encryption failed`. Upgrade to 0.5.1 or later instead; it reads
those credentials and the ones 0.5.0 wrote.

0.6.0 changes how a stored credential is sealed. At its first start, before the seed runs, it
reseals every credential an earlier version wrote, keeping each value and policy, and logs one
`legacy credentials resealed` line with the counts resealed, skipped and failed. Each resealed
credential gets a new `revision`, so a client that kept a revision from before the upgrade reads
the credential again before its next write. Earlier versions cannot open a resealed credential.

On SQLite the start first writes `<data-dir>/backups/gatehouse-pre-0.6.0.db`, a whole copy of the
database before any reseal, private like the hourly copy. It is written only while an earlier
version's credentials remain and is never replaced or removed. If it cannot be written, the start
stops at step `pre-reseal database copy` and nothing is resealed. The hourly copy
`backups/gatehouse.db` is not a rollback: the first copy after the start replaces it. To go back
to 0.5.1:

1. Stop Gatehouse.
2. Move the database file the URL names aside, and delete its `-wal`, `-shm` and `-journal`
   files if they exist.
3. Copy `backups/gatehouse-pre-0.6.0.db` to that path, owned by the server's user, mode 0600.
4. Keep `vault.key` and `identity/` as they are, and start 0.5.1.

Anything written after the 0.6.0 start is lost. On Postgres the server writes no copy and logs a
warning before it reseals; take a `pg_dump` before the upgrade and restore it to go back.

Every build starts on databases that earlier releases recorded (0.4.0 onward) and must open
them with no change to the seed, so an upgrade from any recorded release is tested.
