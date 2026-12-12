# Session notifications

Gatehouse supports both live database-managed notification destinations and optional read-only static TOML destinations. The background delivery worker runs unconditionally so newly created destinations start delivering immediately without a server restart.

## Dynamic notification destinations

Manage destinations through the API or under **Settings -> Me -> Notifications**:

- `GET /api/v1/notification-destinations` lists visible dynamic destinations merged with read-only static TOML entries (static URL paths are masked as `https://<host>/***` for non-admins).
- `GET /api/v1/notification-destinations/{id}` returns one destination.
- `PUT /api/v1/notification-destinations/{id}` creates or updates a dynamic destination with optimistic concurrency (`expected_revision`).
- `DELETE /api/v1/notification-destinations/{id}` deletes a dynamic destination (`expected_revision` query parameter or JSON body). Static TOML entries cannot be modified or deleted.
- `POST /api/v1/notification-destinations/{id}/test` sends a synthetic test event and returns delivery status (rate-limited to 5 requests per minute per actor).

Destination mutations and test sends require full-account scope (delegated or scoped API tokens are rejected). Only administrators can create or edit `shared = true` destinations or assign destinations to other users.

Each destination supports `ntfy` or `webhook` kinds, custom `X-*` default headers, and four auth modes backed by a Vault `notification` credential created under **Settings -> Secrets** (**Notification** secret type, requiring no profiles or harnesses, with recipient matching the exact `<destination_id>`; shared destinations require a Server-owned Vault credential):

- `none`
- `bearer` (`Authorization: Bearer <secret>`)
- `custom_header` (custom `X-*` header carrying `<secret>`)
- `hmac_sha256` (custom `X-*` header carrying `sha256=<hex>` over the exact rendered wire body bytes)

Reserved routing and auth headers (`Authorization`, `Host`, `Content-Type`, `Content-Length`, `Idempotency-Key`, `Title`, `X-Forwarded-*`, `X-Original-*`, `X-HTTP-Method-Override`, and the configured auth header) are rejected in both default headers and per-rule headers. Outbound requests enforce HTTPS-only URLs, DNS-pinned public IP checks, and disabled redirects. Set `MOCHIBA_NOTIFICATIONS_ALLOWED_HOSTS` (comma-separated hosts or `host:port`) to permit private/homelab targets and `GATEHOUSE_ASSET_CA_FILE` for custom CA certificates.

## Static TOML destinations (optional)

Set `MOCHIBA_NOTIFICATIONS` to a local TOML file on the gateway to provide read-only static destinations alongside dynamic ones. Each destination has an exact HTTPS URL and either an explicit list of Mochiba actor IDs or `shared = true`. An optional `bearer_file` supplies the destination credential. Use a separate destination for each private ntfy topic.

```toml
[destinations.personal]
url = "https://ntfy.example.org/build-updates"
users = ["01900000-0000-7000-8000-000000000001"]
bearer_file = "/run/secrets/ntfy-token"

[destinations.team-webhook]
url = "https://hooks.example.org/events"
shared = true
```

## Rules and reliable delivery

Under **Settings -> Me -> Notifications** (`GET/PUT /api/v1/me/notifications`), choose any enabled dynamic or static destination, events, and delivery type. ntfy sends a plain message with the event as its title. HTTP requests support POST, PUT and PATCH, custom `X-*` headers, and a JSON or plain text body. The template fields are `{{event}}`, `{{session}}`, and `{{sequence}}`.

Notification rules apply to the whole account. Sign in to manage them, or use an API
token with the account's full profile and execution-target access. If a destination
becomes unavailable, its saved rule can still be removed.

The gateway records pending sends with the originating event, retries failed deliveries eight times with exponential backoff, and sends a stable `Idempotency-Key`. Disabling the account, disabling the destination, or editing rules cancels pending deliveries awaiting their next attempt.

## Browser Web Push

Gatehouse supports self-hosted RFC 8292 VAPID and RFC 8291 (`aes128gcm`) Web Push
notifications so approvals, network prompts, input requests, turn outcomes, and
session failures can reach desktop browsers and installed mobile PWAs.

- **Key management**: On startup, Gatehouse loads or creates a `0600` PKCS#8 P-256
  keypair at `<data-dir>/vapid.key` (overridable with `MOCHIBA_VAPID_KEY_FILE`).
  The parent directory and key file must be private (`0700` / `0600`) and non-symlinked.
- **Configuration**:
  - `MOCHIBA_WEB_PUSH`: enabled by default; set to `false` or `0` to disable.
  - `MOCHIBA_VAPID_KEY_FILE`: absolute path to a private PKCS#8 P-256 key file.
  - `MOCHIBA_VAPID_SUBJECT`: RFC 8292 `sub` claim (`https://...` or `mailto:user@host`).
    Defaults to an `https://` `browser_origin` when configured, or `mailto:gatehouse@localhost`.
    Apple Web Push (`web.push.apple.com`) rejects `mailto:...@localhost`; configure an
    `https://` browser origin or a real contact address in `MOCHIBA_VAPID_SUBJECT` for iOS/Safari.
- **HTTPS requirement**: Browsers require a secure context (`https://`, or `localhost`
  in development) to register the `/sw.js` service worker and subscribe to push.
- **Zero-secret payloads**: Every push message is end-to-end encrypted with a fresh
  ephemeral P-256 key and contains only the event label, sanitized session title,
  event kind, and `/sessions/<id>` deep link. Prompts, diffs, and credentials are
  never included.
- **Authorization and pruning**: All `/api/v1/browser/push/*` endpoints require a browser
  session cookie (`gh_session`) with full account profile and execution-target grants
  (restricted tokens are rejected with `403`). Subscriptions returning `404` or `410`
  from the push service are pruned automatically without blocking the delivery queue.
