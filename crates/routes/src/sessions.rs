use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::{egress, sessions, streams};
use mochiba_state::Gatehouse;

pub fn sessions() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/sessions/stream", get(streams::catalog_stream))
        .route("/api/v1/sessions/{id}", get(sessions::session))
        .route("/api/v1/sessions/{id}/stream", get(streams::session_stream))
        .route(
            "/api/v1/sessions/{id}/network/stream",
            get(streams::egress_stream),
        )
        .route(
            "/api/v1/sessions/{id}/network/quick-rule",
            post(egress::quick_rule),
        )
        .route("/api/v1/sessions/{id}/events", get(sessions::events))
        .route("/api/v1/sessions/{id}/commands", post(sessions::command))
        .route(
            "/api/v1/sessions/{id}/commands/{command}",
            get(sessions::command_delivery),
        )
}
