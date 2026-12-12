use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::sync::OnceLock;

const ICON_SVG: &[u8] = include_bytes!("../assets/icon.svg");
const ICON_192_PNG: &[u8] = include_bytes!("../assets/icon-192.png");
const ICON_512_PNG: &[u8] = include_bytes!("../assets/icon-512.png");
const APPLE_TOUCH_ICON_PNG: &[u8] = include_bytes!("../assets/apple-touch-icon.png");
const FAVICON_SVG: &[u8] = include_bytes!("../assets/favicon.svg");
const FAVICON_ICO: &[u8] = include_bytes!("../assets/favicon.ico");
const SW_TEMPLATE: &str = include_str!("../assets/sw.js");

const MANIFEST_JSON: &str = r##"{
  "name": "Gatehouse",
  "short_name": "Gatehouse",
  "display": "standalone",
  "start_url": "/",
  "scope": "/",
  "background_color": "#000000",
  "theme_color": "#000000",
  "icons": [
    {
      "src": "/icons/icon.svg",
      "sizes": "any",
      "type": "image/svg+xml",
      "purpose": "any"
    },
    {
      "src": "/icons/icon-192.png",
      "sizes": "192x192",
      "type": "image/png",
      "purpose": "any maskable"
    },
    {
      "src": "/icons/icon-512.png",
      "sizes": "512x512",
      "type": "image/png",
      "purpose": "any maskable"
    }
  ]
}"##;

const REVALIDATE_CACHE_CONTROL: &str = "no-cache, max-age=0, must-revalidate";
const IMMUTABLE_ICON_CACHE_CONTROL: &str = "public, max-age=86400";

static SERVICE_WORKER_BODY: OnceLock<String> = OnceLock::new();

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn manifest() -> Response {
    asset_response(
        MANIFEST_JSON.as_bytes(),
        "application/manifest+json; charset=utf-8",
        REVALIDATE_CACHE_CONTROL,
    )
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn service_worker() -> Response {
    let body = SERVICE_WORKER_BODY
        .get_or_init(|| SW_TEMPLATE.replace("__GATEHOUSE_VERSION__", env!("CARGO_PKG_VERSION")));
    let mut response = asset_response(
        body.as_bytes(),
        "application/javascript; charset=utf-8",
        REVALIDATE_CACHE_CONTROL,
    );
    response
        .headers_mut()
        .insert("service-worker-allowed", HeaderValue::from_static("/"));
    response
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn icon_svg() -> Response {
    asset_response(
        ICON_SVG,
        "image/svg+xml; charset=utf-8",
        IMMUTABLE_ICON_CACHE_CONTROL,
    )
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn icon_192() -> Response {
    asset_response(ICON_192_PNG, "image/png", IMMUTABLE_ICON_CACHE_CONTROL)
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn icon_512() -> Response {
    asset_response(ICON_512_PNG, "image/png", IMMUTABLE_ICON_CACHE_CONTROL)
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn apple_touch_icon() -> Response {
    asset_response(
        APPLE_TOUCH_ICON_PNG,
        "image/png",
        IMMUTABLE_ICON_CACHE_CONTROL,
    )
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn favicon_svg() -> Response {
    asset_response(
        FAVICON_SVG,
        "image/svg+xml; charset=utf-8",
        IMMUTABLE_ICON_CACHE_CONTROL,
    )
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn favicon_ico() -> Response {
    asset_response(FAVICON_ICO, "image/x-icon", IMMUTABLE_ICON_CACHE_CONTROL)
}

fn asset_response(
    body: &'static [u8],
    content_type: &'static str,
    cache_control: &'static str,
) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static(cache_control),
            ),
        ],
        body,
    )
        .into_response()
}
