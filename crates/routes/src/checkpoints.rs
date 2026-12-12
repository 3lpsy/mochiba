use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::{checkpoints, review};
use mochiba_state::Gatehouse;

pub fn checkpoints() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/sessions/{id}/checkpoints", get(checkpoints::list))
        .route(
            "/api/v1/sessions/{id}/checkpoints/{sequence}/changes",
            get(review::changes),
        )
        .route(
            "/api/v1/sessions/{id}/checkpoints/{sequence}/restore",
            post(checkpoints::restore),
        )
        .route(
            "/api/v1/sessions/{id}/checkpoints/{sequence}/fork",
            post(checkpoints::fork),
        )
        .route(
            "/api/v1/sessions/{id}/checkpoints/{sequence}/revert",
            post(checkpoints::revert),
        )
        .route(
            "/api/v1/sessions/{id}/restored-history",
            get(checkpoints::history),
        )
}
