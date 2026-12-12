use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers_sessions::{streams, terminal};
use mochiba_state::Gatehouse;

pub fn terminal() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{session}/terminals",
            get(terminal::list).post(terminal::open),
        )
        .route(
            "/api/v1/sessions/{session}/terminals/{terminal}",
            get(terminal::output).delete(terminal::close),
        )
        .route(
            "/api/v1/sessions/{session}/terminals/{terminal}/stream",
            get(streams::terminal_stream),
        )
        .route(
            "/api/v1/sessions/{session}/terminals/{terminal}/input",
            post(terminal::input),
        )
        .route(
            "/api/v1/sessions/{session}/terminals/{terminal}/resize",
            post(terminal::resize),
        )
}
