# Workflows

Open **Settings -> Workflows** to save a named sequence of up to 16 prompts. Choose a source thread for its profile and session settings. Run the steps in that thread, start a fresh session on its worker, or use a deployable worker template available to the same profile. A fresh session starts without the source transcript. The gateway rechecks the owner's current permissions and the original request's grant before each dispatch.

## Scheduling (once, interval, and 5-field cron)

Run a workflow manually or attach a schedule:

- **Once**: set `start_at` without `interval_seconds` or `cron`.
- **Repeating interval**: set `start_at` and `interval_seconds` (`60..=31622400`).
- **5-field cron**: set `cron` (`minute hour day-of-month month day-of-week`) and optional `timezone` (mutually exclusive with `interval_seconds`).

Cron expressions support `*`, `*/n`, `a`, `a-b`, `a-b/n`, `a/n`, lists (up to 32 items per field), month names (`JAN`..`DEC`), and weekday names (`SUN`..`SAT`). `SUN`, `0`, and `7` all denote Sunday; ranges ending in `SUN` or `7` such as `FRI-SUN` expand to `{Fri, Sat, Sun}`, while genuinely reversed ranges such as `5-2` or `FRI-TUE` are rejected. Impossible dates such as `0 0 31 2 *` are rejected at save time. When both day-of-month and day-of-week are restricted, Vixie cron union semantics apply.

Supported `timezone` values are `UTC`, `Z`, fixed offsets `±HH:MM` (`-12:00..=+14:00`), `UTC±H[:MM]`, and `Etc/GMT±H` using POSIX inverted signs (`Etc/GMT+5` equals `UTC-05:00`; `Etc/GMT-5` equals `UTC+05:00`). In **Settings -> Workflows**, the editor provides preset cron chips, timezone selection, and live client-side validation displaying a human-readable summary and the next 3 run times. Workflows with an active webhook display a `Webhook active` badge on the list row, and the collapsible **Webhook** panel manages enable/rotate/disable actions, once-only secret reveal with `curl` snippets, and paginated delivery receipts.

Repeating and cron schedules coalesce missed slots across downtime. Resuming a paused cron workflow advances a stale `next_at` to the next future cron slot instead of firing immediately off-schedule. The gateway admits one active run per workflow. Pausing holds new steps, including steps in an active run. Canceling drops remaining steps. A turn already handed to the worker can finish.

## Reading and deleting a workflow

`GET /api/v1/workflows/{id}` returns the owner's workflow (`404` for anyone else, administrators
included). `DELETE /api/v1/workflows/{id}?expected_revision=N` answers `204`, `404` when absent and
`409` on a revision mismatch or while a run is queued or active (cancel it first). It removes the
schedule and the webhook with its sealed secret, and keeps run history.
[Gatehouse](GATEHOUSE.md#workflows) has the full shapes.

## Authenticated inbound webhooks

Workflow owners can enable an authenticated inbound webhook trigger per workflow:

- `GET /api/v1/workflows/{id}/webhook` returns webhook metadata (`enabled`, `secret_prefix`, `created_at`, `rotated_at`).
- `POST /api/v1/workflows/{id}/webhook` enables the webhook and returns the 256-bit secret (`mch_whsec_...`) once.
- `POST /api/v1/workflows/{id}/webhook/rotate` rotates the secret (invalidating the previous secret immediately) and returns the new secret once.
- `DELETE /api/v1/workflows/{id}/webhook` disables the webhook and deletes its sealed secret immediately.
- `GET /api/v1/workflows/{id}/webhook/deliveries` lists recent webhook delivery receipts newest-first (trimmed to the latest 100 per workflow by the background sweeper).
- `POST /api/v1/webhooks/workflows/{workflow_id}` triggers the workflow using one of:
  - `X-Mochiba-Signature-256: sha256=<hex>` or `X-Hub-Signature-256: sha256=<hex>` (constant-time HMAC-SHA256 over the raw request body)
  - `Authorization: Bearer <secret>` or `X-Gitlab-Token: <secret>` (constant-time SHA-256 comparison)

Webhook trigger hardening and limits:

- Payload cap: 64 KiB (`413 Payload Too Large`).
- Browser CSRF isolation: requests carrying a browser session cookie to `/api/v1/webhooks/*` are rejected with `403 Forbidden`.
- Rate limiting: pre-auth invalid attempts are throttled separately (60 per minute per source) from the post-auth per-workflow quota (10 valid triggers per minute per workflow -> `429 Too Many Requests`).
- Idempotency: `X-Mochiba-Delivery`, `X-GitHub-Delivery`, `X-Gitea-Delivery`, or `Idempotency-Key` deduplicates repeated deliveries for 24 hours.
- Template interpolation: step prompts can reference `{{webhook.event}}`, `{{webhook.delivery_id}}`, `{{webhook.body}}` (bounded to 4096 bytes), and `{{webhook.json.<path>}}` (up to 4 dot segments, bounded to 512 bytes) in a single non-recursive UTF-8-safe pass. If any step renders empty or whitespace-only, the request is rejected with `400 Bad Request`.

## Run history and toggle

Run history records each dispatched turn, its trigger (`manual`, `scheduled`, or `webhook`), and its result and links to its session. A workflow advances after the matching turn finishes successfully. A restart resumes the persisted assignment. An unresolved run expires after seven days. Archiving preserves history and pauses the schedule. Restore and resume to use it again.

Set `MOCHIBA_WORKFLOWS=false` to disable new definitions, manual starts, webhook triggers, and scheduler dispatch. Existing definitions and evidence remain readable, and users can still pause, cancel, disable webhooks, and archive. Cleanup for dedicated sessions and worker leases continues.
