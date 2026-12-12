use axum::{Router, routing::get};
use mochiba_handlers::health;
use mochiba_state::Gatehouse;

pub fn health() -> Router<Gatehouse> {
    Router::new()
        .route("/health", get(health::health))
        .route("/ready", get(health::ready))
}
