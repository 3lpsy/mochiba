use axum::{Router, routing::get};
use mochiba_handlers_sessions::{images, messages};
use mochiba_state::Gatehouse;

pub fn messages() -> Router<Gatehouse> {
    Router::new().route(
        "/api/v1/sessions/{id}/messages",
        get(messages::messages).post(images::message),
    )
}
