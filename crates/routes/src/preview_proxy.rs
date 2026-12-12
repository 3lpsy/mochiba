use axum::{Router, routing::any};
use mochiba_handlers::preview_proxy;
use mochiba_state::Gatehouse;

pub fn preview_proxy() -> Router<Gatehouse> {
    Router::new()
        .route("/p/{token}/", any(preview_proxy::proxy))
        .route("/p/{token}/{*path}", any(preview_proxy::proxy))
}
