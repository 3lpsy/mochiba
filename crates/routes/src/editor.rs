use axum::{Router, routing::post};
use mochiba_handlers::editor;
use mochiba_state::Gatehouse;

pub fn editor() -> Router<Gatehouse> {
    Router::new().route("/api/v1/sessions/{id}/editor", post(editor::launch))
}
