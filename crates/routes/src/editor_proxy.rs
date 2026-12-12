use axum::{Router, routing::any};
use mochiba_handlers::proxy;
use mochiba_state::Gatehouse;

pub fn editor_proxy() -> Router<Gatehouse> {
    Router::new()
        .route("/e/{token}/", any(proxy::proxy))
        .route("/e/{token}/{*path}", any(proxy::proxy))
}
