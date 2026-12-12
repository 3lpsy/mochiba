# Attachments, images, and model selection

Session attachments and legacy image uploads belong to a session and its owner. Every endpoint rechecks the authenticated principal, session owner, current profile, execution target, and action grants. Administrator status does not bypass session ownership.

## Session attachments API

Disk-backed session attachments store lossless originals on disk under private `0o700`/`0o600` directories with lightweight metadata in the Gatehouse document store.

- `POST /api/v1/sessions/{id}/attachments?filename=<utf8_percent_encoded>&attachment_id=<optional_uuid>&expected_sha256=<optional_hex>`: streams raw attachment bytes directly to disk with route-specific body-limit bypass while keeping the 2 MiB global JSON limit intact on all other routes. Enforces a 10 MiB limit for images and a 50 MiB limit for general files, up to 500 attachments and 512 MiB per session. Retrying with the same `attachment_id`, filename, and SHA-256 is idempotent; mismatched payloads return HTTP 409.
- `GET /api/v1/sessions/{id}/attachments`: lists attachment metadata for the session (requires `send_input` or `browse_files`, allowed on ended sessions).
- `GET /api/v1/sessions/{id}/attachments/{attachment_id}?download=<0|1>`: streams the lossless original with HTTP `Range` (`206 Partial Content`, `Accept-Ranges: bytes`, `416` on unsatisfiable ranges), `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, and RFC 5987 UTF-8 `Content-Disposition`.
- `DELETE /api/v1/sessions/{id}/attachments/{attachment_id}`: deletes an unreferenced draft attachment on an active session. Referenced attachments return HTTP 409.

### Classification, previews, and per-type CSP

The server sniffs magic bytes (first 8 KiB) rather than trusting client `Content-Type` headers. PNG, JPEG, and WebP files are decoded under strict `image::Limits` (`8192x8192`, 128 MiB allocation). GIF headers (`GIF87a`/`GIF89a`) are validated in pure Rust for `1..=8192` dimensions. Spoofed media extensions are rejected.

Raster PNG, JPEG, and WebP uploads over 160 KiB retain their lossless original on disk and generate a bounded `<= 160 KiB` JPEG preview so up to four inline images fit cleanly within the 900 KiB `SendRichMessage` delivery limit.

Response security headers vary by verified media type:

- Verified `%PDF-` served inline (`download != 1`): `Content-Disposition: inline` with `Content-Security-Policy: default-src 'none'; object-src 'self'; frame-ancestors 'self'` (omitting `sandbox` so browser PDF viewers render inline inside iframes).
- Safe inline media (`image/png`, `image/jpeg`, `image/webp`, `image/gif`, `audio/*`, `video/*`, `text/plain`, `text/markdown`, `text/csv`, `application/json`): `Content-Disposition: inline` with `Content-Security-Policy: default-src 'none'; sandbox`.
- Active or untrusted types (`text/html`, `image/svg+xml`, archives, binaries, or `?download=1`): `Content-Disposition: attachment` with `Content-Security-Policy: default-src 'none'; sandbox`.

### Message submission and workspace staging

- `POST /api/v1/sessions/{id}/messages`: accepts `{command_id, turn_id, text, image_ids?, text_files?, attachment_ids?, stage_attachments?}` and returns `{accepted:true}` after durable admission.

When `attachment_ids` is provided, a message accepts up to 100 attachments total (`image_ids + text_files + attachment_ids <= 100`). Up to four raster previews are attached inline in `SendRichMessage` within the 900 KiB wire ceiling. Overflow images (#5 and above), high-resolution originals exceeding 160 KiB, and non-image files (PDF, GIF, SVG, audio, video, CSV, JSON, code, Markdown, HTML, archives, binaries, large text pastes) are staged into `.mochiba-attachments/<short_id>-<sanitized_name>` via the internal orchestrator `StageAttachment` operation (pulled over the mTLS `SessionAttachment` gRPC RPC) and listed in a compact `[Attached files in workspace]` manifest appended to the prompt text. If staging is unavailable, small UTF-8 text files up to 32 KiB fall back to inline text fences; larger or binary files fail closed.

`UserMessage` history persists lightweight `attachments` metadata (`attachment_id`, `filename`, `media_type`, `kind`, `byte_size`, dimensions, and `staged_path`) atomically alongside command admission. Command idempotency fingerprints include `(attachment_id, sha256)` pairs. A periodic background sweeper reaps `.tmp-*`/`.staging-*` files older than 1 hour, unreferenced draft attachments older than 24 hours, and attachment directories for deleted sessions.

## Legacy image uploads

Legacy endpoints remain intact for backwards compatibility:

- `POST /api/v1/sessions/{id}/images`: `{image_id, media_type, data_base64}`; returns `{image_id}` (PNG/JPEG/WebP, up to 512 KiB, 4096px, 64 images per session).
- `GET /api/v1/sessions/{id}/images/{image_id}`: private raster bytes with `X-Content-Type-Options: nosniff`.
- Without `attachment_ids`, `POST /api/v1/sessions/{id}/messages` retains the legacy limit of four attachments (`image_ids + text_files <= 4`) and 32 KiB per inline text file.

## Model selection

`SelectModel {model}` is a normal session command requiring `send_input`. `ModelChanged {model}` confirms provider acceptance. Claude sends `set_model` and waits for the matching control response. Codex applies the model to the next `turn/start`; OpenCode applies it to the next `prompt_async`. Those providers emit the confirmation after accepting that turn. A queued model selection alone does not confirm a change.

Claude receives base64 image content blocks. Codex receives inline image URLs. OpenCode receives file parts with inline image URLs. Model availability and image support still depend on the selected provider/model. Unit tests mock provider protocols; the HTTP attachment and image tests use real decoding, streaming, and persisted assignments.

Native protocol references: [Claude control requests](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/query.py), [Codex input types](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/schema/typescript/v2/UserInput.ts), [OpenCode SDK types](https://github.com/anomalyco/opencode/blob/dev/packages/sdk/js/src/v2/gen/types.gen.ts).


## WebUI composer and rich rendering

- The composer streams DOM `File` and `Blob` handles directly via XHR (`with_credentials`, fresh CSRF token, auth hold support) with bounded 3x parallel uploads, byte-level progress bars, retry reusing the same `RequestId`, and immediate `DELETE` cleanup on remove or clear.
- Plain-text clipboard pastes over 32 KiB (up to 50 MiB) are packaged as named `.txt`, `.json`, or `.md` attachments automatically.
- Assistant replies and plans render structured Markdown (`pulldown-cmark`) with language-aware syntax highlighting, copyable code blocks, offline native MathML (`$...$` / `$$...$$`), and an offline dark-mode Mermaid SVG engine (flowchart, sequence, state, class, ER, mindmap, pie) with Diagram/Source toggle, zoom/pan, fullscreen expand, and `.svg` download.
- Transcript attachments and workspace tabs share `mochiba-webui-component-media`: raster images and SVGs render strictly via `<img src>` with a fullscreen lightbox, verified PDFs render inline in an iframe, audio/video use Range-seekable players, HTML previews run inside `<iframe sandbox="" referrerpolicy="no-referrer" srcdoc="...">`, JSON renders a bounded 2,000-node tree, and CSV/TSV renders a paginated RFC-4180 table.
