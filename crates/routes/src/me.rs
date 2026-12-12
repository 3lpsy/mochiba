use axum::{Router, routing::get};
use mochiba_handlers::me;
use mochiba_state::Gatehouse;

pub fn me() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/me", get(me::me))
        .route("/api/v1/me/account", get(me::account))
        .route(
            "/api/v1/me/preferences",
            get(me::preferences).put(me::update_preferences),
        )
}
