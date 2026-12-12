//! What a deployment relies on: health and readiness, the web UI from `--public-dir`, writes
//! confined to `--data-dir` and `TMPDIR`, and the packaged image's installed layout.
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::Outcome;
use crate::run::Context;

/// Everything a server that only answered reads may leave in its data directory.
const DATA_ENTRIES: [&str; 8] = [
    "attachments",
    "gatehouse.db",
    "gatehouse.db-journal",
    "gatehouse.db-wal",
    "gatehouse.db-shm",
    "identity",
    "vapid.key",
    "vault.key",
];
const WORKSPACE_ARTIFACTS_PREFIX: &str = "workspace-artifacts-v1-";

/// Returns whether a top-level entry in `--data-dir` is created legitimately by Gatehouse.
pub(crate) fn is_allowed_data_entry(name: &str) -> bool {
    DATA_ENTRIES.contains(&name) || name.starts_with(WORKSPACE_ARTIFACTS_PREFIX)
}
const IDENTITY_ENTRIES: [&str; 2] = ["authority.pem", "authority.lock"];
const JS_TYPES: [&str; 2] = ["text/javascript", "application/javascript"];
const IMAGE_SSL_CERT_FILE: &str = "/etc/ssl/cert.pem";
const WEB_BUNDLE_FILES: [&str; 8] = [
    "index.html",
    "app.css",
    "webui.js",
    "webui_bg.wasm",
    "assets/fonts/inter-latin-wght-normal.woff2",
    "assets/fonts/inter-latin-wght-italic.woff2",
    "assets/fonts/OFL-1.1-LICENSE",
    "assets/vendor/openobserve-rum.js",
];
const WEB_FONT_ROUTES: [&str; 2] = [
    "/assets/fonts/inter-latin-wght-normal.woff2",
    "/assets/fonts/inter-latin-wght-italic.woff2",
];

/// `GET /health` and `GET /ready` are public probes reporting readiness and this release version.
pub async fn health(context: &Context<'_>) -> Outcome {
    for route in ["/health", "/ready"] {
        let reply = context.http.ok(route).await?;
        reply.ensure_type(route, "application/json")?;
        if reply.header("cache-control") != Some("no-store") {
            return Err(format!("GET {route} does not set Cache-Control: no-store"));
        }
        let payload: serde_json::Value = serde_json::from_slice(&reply.body)
            .map_err(|e| format!("GET {route}: invalid JSON: {e}"))?;
        if payload.get("ready").and_then(serde_json::Value::as_bool) != Some(true) {
            return Err(format!("GET {route} did not report ready=true"));
        }
        if payload.get("version").and_then(serde_json::Value::as_str)
            != Some(env!("CARGO_PKG_VERSION"))
        {
            return Err(format!("GET {route} reported a different release version"));
        }
    }
    Ok(())
}

/// The web UI served from `--public-dir`: HTML shell, assets, SPA fallback and API 404 isolation.
pub async fn ui(context: &Context<'_>) -> Outcome {
    let http = context.http;
    let index = http.ok("/").await?;
    index.ensure_type("/", "text/html")?;
    ensure_revalidates("/", index.header("cache-control"))?;
    let html = String::from_utf8_lossy(&index.body);
    if !html.contains("<html") || !html.contains("\"/app.css\"") {
        return Err("index.html does not load /app.css".into());
    }
    let css = http.ok("/app.css").await?;
    css.ensure_type("/app.css", "text/css")?;
    ensure_revalidates("/app.css", css.header("cache-control"))?;
    if css.body.is_empty() {
        return Err("/app.css is empty".into());
    }
    if context.server.is_image_bundle {
        if !html.contains("'/webui.js'") && !html.contains("\"/webui.js\"") {
            return Err("index.html does not load /webui.js".into());
        }
        let js = http.ok("/webui.js").await?;
        js.ensure_any_type("/webui.js", &JS_TYPES)?;
        if js.body.is_empty() {
            return Err("/webui.js is empty".into());
        }
        let wasm = http.ok("/webui_bg.wasm").await?;
        wasm.ensure_type("/webui_bg.wasm", "application/wasm")?;
        if !wasm.body.starts_with(b"\0asm") {
            return Err("/webui_bg.wasm is not a WebAssembly module".into());
        }
        let rum = http.ok("/assets/vendor/openobserve-rum.js").await?;
        rum.ensure_any_type("/assets/vendor/openobserve-rum.js", &JS_TYPES)?;
        if rum.body.is_empty() {
            return Err("/assets/vendor/openobserve-rum.js is empty".into());
        }
        for route in WEB_FONT_ROUTES {
            let font = http.ok(route).await?;
            font.ensure_type(route, "font/woff2")?;
            ensure_revalidates(route, font.header("cache-control"))?;
            if !font.body.starts_with(b"wOF2") {
                return Err(format!("{route} is not a WOFF2 font"));
            }
        }
    }
    if http.ok("/sessions").await?.body != index.body {
        return Err("a client route does not fall back to index.html".into());
    }
    match http.get("/api/v1/does-not-exist").await?.status {
        404 => Ok(()),
        status => Err(format!("a missing API route answered {status}, not 404")),
    }
}

fn ensure_revalidates(route: &str, cache_control: Option<&str>) -> Outcome {
    if cache_control.is_some_and(|value| value.contains("no-cache")) {
        Ok(())
    } else {
        Err(format!(
            "GET {route}: expected no-cache revalidation, got {cache_control:?}"
        ))
    }
}

fn entries(directory: &Path) -> Outcome<BTreeSet<String>> {
    let read = |e: std::io::Error| format!("cannot list {}: {e}", directory.display());
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(directory).map_err(read)? {
        names.insert(
            entry
                .map_err(read)?
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    Ok(names)
}

/// The server wrote only under `--data-dir` and `TMPDIR`, leaving its working directory empty
/// and leaving no stray files elsewhere in the work tree.
pub fn data(context: &Context<'_>) -> Outcome {
    let found = entries(&context.server.data_dir)?;
    for required in ["gatehouse.db", "identity", "vault.key"] {
        if !found.contains(required) {
            return Err(format!("the data directory holds no {required}"));
        }
    }
    if let Some(stray) = found.iter().find(|name| !is_allowed_data_entry(name)) {
        return Err(format!("the data directory holds an unexpected {stray}"));
    }
    let identity = entries(&context.server.data_dir.join("identity"))?;
    if !identity.contains("authority.pem") {
        return Err("the identity directory holds no authority.pem".into());
    }
    if let Some(stray) = identity
        .iter()
        .find(|name| !IDENTITY_ENTRIES.contains(&name.as_str()))
    {
        return Err(format!(
            "the identity directory holds an unexpected {stray}"
        ));
    }
    if let Some(stray) = entries(&context.server.working_dir)?.first() {
        return Err(format!("the server wrote {stray} in its working directory"));
    }
    let expected_state: BTreeSet<&str> = if context.server.is_image_bundle {
        ["cwd", "data", "secrets", "server.log", "tmp"]
            .into_iter()
            .collect()
    } else {
        ["cwd", "data", "public", "secrets", "server.log", "tmp"]
            .into_iter()
            .collect()
    };
    if let Some(stray) = entries(&context.server.state_dir)?
        .iter()
        .find(|name| !expected_state.contains(name.as_str()))
    {
        return Err(format!("unexpected file {stray} written outside data_dir"));
    }
    if let Some(stray) = entries(&context.request.work_root)?
        .iter()
        .find(|name| name.as_str() != "server")
    {
        return Err(format!("unexpected file {stray} written in work_root"));
    }
    Ok(())
}

/// The packaged image: working directory `/`, `SSL_CERT_FILE`, `/usr/local/bin/gatehouse` and
/// `/usr/local/share/mochiba/web` with the expanded UI bundle and no private `bundle.json`.
pub fn layout(context: &Context<'_>) -> Outcome {
    let root = context
        .request
        .image_root()
        .ok_or("layout needs an image bundle root ending in /usr/local")?;
    let resolve = |path: &Path| {
        path.canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    let cwd =
        std::env::current_dir().map_err(|e| format!("cannot read the working directory: {e}"))?;
    if resolve(&cwd)? != resolve(root)? {
        return Err(format!(
            "the working directory is {}, not the image's /",
            cwd.display()
        ));
    }
    if std::env::var("SSL_CERT_FILE").as_deref() != Ok(IMAGE_SSL_CERT_FILE) {
        return Err(format!(
            "the image does not set SSL_CERT_FILE={IMAGE_SSL_CERT_FILE}"
        ));
    }
    let binary = context.request.executable();
    let binary_info = std::fs::symlink_metadata(&binary)
        .map_err(|e| format!("missing /usr/local/bin/gatehouse: {e}"))?;
    if !binary_info.is_file() || binary_info.mode() & 0o111 == 0 {
        return Err("/usr/local/bin/gatehouse is not an executable regular file".into());
    }
    let web_dir = context
        .request
        .image_web_dir()
        .ok_or("missing image web directory")?;
    for file in WEB_BUNDLE_FILES {
        let path = web_dir.join(file);
        let info = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("missing /usr/local/share/mochiba/web/{file}: {e}"))?;
        if !info.is_file() {
            return Err(format!(
                "/usr/local/share/mochiba/web/{file} is not a regular file"
            ));
        }
    }
    if web_dir.join("bundle.json").exists() {
        return Err("the private bundle.json manifest was expanded into the image".into());
    }
    Ok(())
}
