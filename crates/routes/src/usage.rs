use axum::{Router, routing::get};
use mochiba_handlers_sessions::usage;
use mochiba_state::Gatehouse;

pub fn usage() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/sessions/{id}/usage", get(usage::usage))
        .route(
            "/api/v1/ratecards/{id}",
            get(usage::get).put(usage::save).delete(usage::delete),
        )
        .route("/api/v1/ratecards", get(usage::list))
        .route("/api/v1/sessions/{id}/usage/summary", get(usage::summary))
        .route("/api/v1/usage/report", get(usage::report))
}
