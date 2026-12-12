use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::goals;
use mochiba_state::Gatehouse;

pub fn goals() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{id}/goal",
            get(goals::read).put(goals::start),
        )
        .route("/api/v1/sessions/{id}/goal/control", post(goals::control))
}
