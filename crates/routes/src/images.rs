use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::images;
use mochiba_state::Gatehouse;

pub fn images() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/sessions/{id}/images", post(images::upload))
        .route("/api/v1/sessions/{id}/images/{image}", get(images::preview))
}
