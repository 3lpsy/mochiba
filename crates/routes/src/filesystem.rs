use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::filesystem;
use mochiba_state::Gatehouse;

pub fn filesystem() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/sessions/{id}/filesystem", post(filesystem::submit))
        .route(
            "/api/v1/sessions/{id}/filesystem/content",
            get(filesystem::content),
        )
        .route(
            "/api/v1/sessions/{id}/filesystem/{request}",
            get(filesystem::result),
        )
}
