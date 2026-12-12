# mochiba-runtime-check

Runtime harness for the `test-runtime` and `test-runtime-image` gates. forge-ci hands it the
exact `gatehouse` binary built by CI, alone or inside the unpacked server image; it starts that
binary on loopback and checks what a deployment relies on. It compiles nothing and never ships.

`mochiba-runtime-check --request <path>` reads the forge-ci request (`bundle_root`, a private
`work_root`, `results_path` and the `inventory` of cases), enforces user `10001:10001` and writes
one result per case.

The server starts as `gatehouse server run` on SQLite with a cleared environment (only `TMPDIR`
and `GATEHOUSE_LOG_FORMAT=text`), an ephemeral self-signed gRPC TLS certificate, free loopback HTTP
and gRPC ports, a read-only empty working directory and `--public-dir` pointed at the packaged web
bundle (in image mode) or a read-only fixture directory (in bundle mode).

| Case | Checks |
| --- | --- |
| `health` | `GET /health` and `GET /ready` return 200 JSON with `Cache-Control: no-store`, `ready: true` and this release version |
| `ui` | `/` serves `index.html`, `/app.css` and (in image mode) `/webui.js`, `/webui_bg.wasm`, `/assets/fonts/inter-latin-wght-{normal,italic}.woff2` (`font/woff2`) and `/assets/vendor/openobserve-rum.js` with `no-cache` revalidation; client routes fall back to `index.html`; `/api/v1/*` misses return 404 |
| `data` | Only expected database, identity and vault files exist under `--data-dir`; the working directory stays empty and no stray files land outside `--data-dir` and `TMPDIR` |
| `layout` | Image only: working directory is the image's `/`, `SSL_CERT_FILE=/etc/ssl/cert.pem`, `/usr/local/bin/gatehouse` is executable, `/usr/local/share/mochiba/web/` holds the expanded web bundle and no `bundle.json` |

After the cases finish, the server receives SIGTERM and must exit cleanly within 15 seconds. On
failure, the harness appends the last 4 KiB of the server log.
