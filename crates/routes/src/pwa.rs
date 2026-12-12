use axum::{Router, routing::get};
use mochiba_handlers::pwa;
use mochiba_state::Gatehouse;

pub fn pwa() -> Router<Gatehouse> {
    Router::new()
        .route("/manifest.webmanifest", get(pwa::manifest))
        .route("/sw.js", get(pwa::service_worker))
        .route("/favicon.ico", get(pwa::favicon_ico))
        .route("/favicon.svg", get(pwa::favicon_svg))
        .route("/icons/icon.svg", get(pwa::icon_svg))
        .route("/icons/icon-192.png", get(pwa::icon_192))
        .route("/icons/icon-512.png", get(pwa::icon_512))
        .route("/icons/apple-touch-icon.png", get(pwa::apple_touch_icon))
}
