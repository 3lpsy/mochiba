# Session filesystem API

Gatehouse forwards authorized filesystem requests to the orchestrator that owns the session. The orchestrator uses the pinned session workspace and checks the owner and file grant again. Paths are relative to the `workspace` root. Parent traversal, symlinks, nested mounts, and protected credential directories are rejected.

| Endpoint | Result |
| --- | --- |
| `POST /api/v1/sessions/{session_id}/filesystem` | Queue a request or return its existing receipt. |
| `GET /api/v1/sessions/{session_id}/filesystem/{request_id}?wait_ms=<0..=2000>` | Return the request and its pending or completed outcome, optionally waiting up to 2000 ms for completion. |
| `GET /api/v1/sessions/{session_id}/filesystem/content?path=<path>&download=<0\|1>` | Stream a workspace file up to 50 MiB with HTTP `Range` support and per-type security headers. |

All endpoints require an authenticated session owner. Cookie mutations also require the browser CSRF token and matching origin. The session grant and current profile must allow:

- `browse_files` for `capabilities`, `stat`, `list`, `read`, `read_chunk`, and `GET /filesystem/content`
- `create_files` for `create`, `mkdir`, `begin_upload` (`expected_version: null`), `write_chunk`/`commit_upload`/`abort_upload` (`is_overwrite: false`), and internal `stage_attachment`
- `write_files` for `write`, `rename`, `begin_upload` (`expected_version: Some(...)`), and `write_chunk`/`commit_upload`/`abort_upload` (`is_overwrite: true`)
- `delete_files` for `delete`

Administrator status does not bypass session ownership. Internal operations (`restore_workspace`, `restore_workspace_archive`, `git` `export`, and `stage_attachment`) are unconditionally rejected with HTTP 403 on public `/filesystem` endpoints.

The POST body is a `FilesystemRequest`: `request_id`, `actor_id`, `session_id`, `root_id`, `path`, and `operation`. Set `root_id` to `workspace`. Operations use a `kind` discriminator:

- `capabilities` and `stat` have no additional fields.
- `list` accepts `after` and `limit`, with at most 256 entries.
- `read` accepts `offset` and `length`, with at most 65,536 bytes per request.
- `read_chunk` accepts `offset` and `length` up to 262,144 bytes (256 KiB), returning base64-encoded bytes, `version`, `total_size`, and `is_eof`. Allowed on live and retained stopped sessions.
- `create` accepts a JSON byte array in `bytes`, with at most 65,536 bytes. An empty array creates an empty file. It publishes a new file atomically and never replaces an existing file.
- `mkdir` creates a single directory at `path` inside an existing parent and never overwrites an existing entry. It returns `directory_created` with the new entry.
- `write` accepts `bytes` (at most 65,536 bytes) and `expected_version` from the preceding read or stat. It returns `written` with the replacement entry. A stale version returns `conflict`; read the current file before choosing whether to save again.
- `begin_upload` accepts `upload_id`, `total_size` (up to 50 MiB), `expected_sha256` (64-character lowercase hex), and optional `expected_version` (`None` for exclusive create, `Some(version)` for version-checked overwrite). Limits each session to 8 concurrent staged uploads, 100 MiB total staged bytes, and a 15-minute idle TTL. Returns `upload_started`.
- `write_chunk` accepts `upload_id`, sequential `offset`, `is_overwrite`, and base64 `data_base64` (1 to 256 KiB decoded). `is_overwrite` must match the staged upload's mode (`expected_version.is_some()`). Returns `chunk_written`.
- `commit_upload` accepts `upload_id`, `is_overwrite`, and `expected_sha256`. Verifies byte count and constant-time SHA-256, applies ownership handoff and permissions, and atomically publishes via `renameat2(RENAME_NOREPLACE)` for create or version-rechecked `renameat` for overwrite. Returns `upload_committed`.
- `abort_upload` accepts `upload_id` and `is_overwrite`, immediately unlinking the daemon-private staged file via RAII cleanup. Returns `upload_aborted`.
- `rename` accepts `destination` (relative to `workspace`, differing from and not nested with `path`) and `expected_version`. It validates target ownership and version, moves the entry atomically with `RENAME_NOREPLACE`, and returns `renamed` with the moved entry. Stale versions or existing destinations return `conflict`.
- `delete` accepts `expected_version`. It validates target ownership and version, removes a regular file (`nlink == 1`) or an empty directory through `unlinkat`, and returns `deleted`. Stale versions or non-empty directories return `conflict`.

The `capabilities` response reports `is_read_supported`, `is_create_supported`, `is_overwrite_supported`, `is_write_supported`, `is_mkdir_supported`, `is_rename_supported`, `is_delete_supported`, `is_session_stopped`, `is_snapshot_supported`, `is_chunked_upload_supported`, `max_upload_bytes`, and `is_attachment_staging_supported`.

Creation, chunked uploads, and `.mochiba-attachments/` staging use daemon-private staging in mode-0700 `.control` on the same filesystem mount (falling back to Linux `O_TMPFILE` for single-shot `create` only on cross-mount workspaces), handing off descriptor ownership with `fchown` and publishing with `renameat2(RENAME_NOREPLACE)` or `linkat`. Orphaned `.chunked-*` staging files older than 1 hour are swept on startup. Directory creation (`mkdir`) stages and sets ownership on the new directory descriptor in private staging before publishing with `RENAME_NOREPLACE` when staging is available, or uses `mkdirat` directly for daemon-owned sessions. Sessions using a distinct harness UID without validated ownership handoff, or container backends without verified host identity mapping, advertise mutations and chunked uploads as unsupported and reject them before writing; read operations remain available. Editing, renaming, and deleting require target ownership matching the session owner UID and reject hard links, symlinks, special files, and protected entries. Existing permission bits are preserved on edits with special bits cleared. The version check detects changes observed before publication; it is not an atomic compare-and-swap against a harness changing the destination between the final check and mutation. Snapshot operations are unsupported. Directory listings and ranged reads are bounded observations of a changing workspace, not snapshots.

## Streaming content and chunk receipt hygiene

`GET /api/v1/sessions/{session_id}/filesystem/content?path=...&download=<0|1>` inspects the file with `stat` (rejecting directories, protected paths, and files over 50 MiB), parses HTTP `Range`, streams 256 KiB `read_chunk` slices while verifying `version` equality on every chunk, and emits the same `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, RFC 5987 `Content-Disposition`, and per-type `Content-Security-Policy` headers (including inline-compatible CSP without `sandbox` for verified `%PDF-` files) as session attachment downloads.

To prevent database growth during large transfers:

- `write_chunk` payloads are compacted out of `filesystem_requests` and `assignments` upon orchestrator acknowledgment, while storing the canonical request hash in `filesystem_chunk_receipts` so identical client retries return the existing outcome and mismatched retries return HTTP 409.
- `read_chunk` payloads remain readable until consumed, then compact immediately after delivery via `GET /filesystem/{request}` or `GET /filesystem/content` (storing the outcome digest in `filesystem_read_receipts`), and a background sweeper compacts abandoned unpolled `read_chunk` records after 5 minutes.

Reuse the same request ID and identical request body when retrying. A changed body with an existing ID is rejected. Gatehouse sequences requests with other session assignments. The orchestrator persists the execution intent before accessing the filesystem and the response before sending it. Reconnection replays the saved response without executing the operation again. Receipts retain at most 256 recent assignments, with a 4 MiB limit for filesystem results; older assignment replay fails closed.

A stopped, completed, or failed session still allows read-only browsing (`capabilities`, `stat`, `list`, `read`, `read_chunk`, and `GET /filesystem/content`) while its workspace remains retained on a connected orchestrator in the same runtime epoch. In that state `capabilities` sets `is_session_stopped: true` and disables every mutation flag. Any mutation request on a stopped session, or any request once the orchestrator disconnects, restarts into a new runtime epoch, or enters `reconciliation_required`, returns HTTP 410. If the retained workspace directory was removed on disk, the orchestrator reports `unavailable`. Completing an individual OpenCode turn keeps the session live. A session still preparing returns HTTP 503. HTTP 409 remains reserved for conflicting request IDs or state changes.

Definite authorization, unsupported-operation, conflict, and existing-file failures do not claim that mutation may have occurred. An `indeterminate` outcome means execution may have occurred but could not be confirmed, including interrupted mutations on a runtime with outstanding work. Inspect the target using a new read or stat request before deciding what to do next. Reusing the original ID does not repeat a mutation.


## WebUI workspace uploads and rich viewers

- Workspace uploads read DOM `File` handles directly without copying 50 MiB files into WASM memory. Files up to 64 KiB use single-shot `create`; larger files up to `max_upload_bytes` stream 256 KiB `Blob::slice` windows through incremental SHA-256 hashing, `begin_upload`, sequential `write_chunk` (with live progress and `abort_upload` cancellation), and `commit_upload`.
- Polling uses bounded server-side long-polling (`?wait_ms=2000`) with progressive backoff (`25ms` to `500ms`) so multi-chunk uploads finish rapidly.
- Media and oversized files open directly via `stat` and `/filesystem/content` without 64 KiB truncation. Editable text files up to 1 MiB load via `read` or `read_chunk`, save via `write` or chunked overwrite, and provide mode switchers for Markdown (Rendered/Source/Edit), HTML (Preview/Source/Edit), JSON (Tree/Source/Edit), CSV (Table/Source/Edit), and Code (Highlighted/Edit).
