use axum::{
    Router,
    routing::{delete, get},
};
use mochiba_handlers_sessions::followups;
use mochiba_state::Gatehouse;

pub fn followups() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{id}/followups",
            get(followups::list).post(followups::add),
        )
        .route(
            "/api/v1/sessions/{id}/followups/{item}",
            delete(followups::cancel),
        )
}
