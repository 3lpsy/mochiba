use axum::{Router, routing::post};
use mochiba_handlers::machines;
use mochiba_state::Gatehouse;

pub fn machines() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/machines/{id}/revoke", post(machines::revoke))
        .route("/api/v1/machines/{id}/sessions", post(machines::start))
        .route(
            "/api/v1/machines/{id}/sessions-with-credentials",
            post(machines::start_credentials),
        )
}
