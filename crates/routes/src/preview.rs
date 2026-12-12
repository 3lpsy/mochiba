use axum::{
    Router,
    routing::{delete, get},
};
use mochiba_handlers::preview;
use mochiba_state::Gatehouse;

pub fn preview() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{id}/preview",
            get(preview::list).post(preview::create),
        )
        .route(
            "/api/v1/sessions/{id}/preview/{preview_id}",
            delete(preview::revoke),
        )
}
