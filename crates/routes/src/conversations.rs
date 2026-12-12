use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::conversations;
use mochiba_state::Gatehouse;

pub fn conversations() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{id}/conversation",
            get(conversations::conversation),
        )
        .route(
            "/api/v1/sessions/{id}/end",
            post(conversations::end).get(conversations::end_status),
        )
        .route(
            "/api/v1/sessions/{id}/switch/preview",
            post(conversations::preview),
        )
        .route("/api/v1/sessions/{id}/switch", post(conversations::switch))
        .route(
            "/api/v1/sessions/{id}/switch/recover",
            post(conversations::recover),
        )
}
