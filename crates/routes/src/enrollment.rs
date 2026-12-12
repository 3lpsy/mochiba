use axum::{Router, routing::post};
use mochiba_handlers::machines;
use mochiba_state::Gatehouse;

pub fn enrollment() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/enrollment-tokens", post(machines::enrollment))
        .route("/api/v1/enrollments/{id}/approve", post(machines::approve))
}
