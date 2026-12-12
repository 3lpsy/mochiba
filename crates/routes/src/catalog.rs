use axum::{
    Router,
    routing::{get, patch},
};
use mochiba_handlers_sessions::catalog;
use mochiba_state::Gatehouse;

pub fn catalog() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/me/thread-search", get(catalog::search))
        .route("/api/v1/catalog/{kind}", get(catalog::list))
        .route("/api/v1/sessions/{id}/metadata", patch(catalog::update))
}
