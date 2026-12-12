use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};
use mochiba_handlers_sessions::attachments;
use mochiba_state::Gatehouse;

pub fn attachments() -> Router<Gatehouse> {
    let upload = Router::new()
        .route(
            "/api/v1/sessions/{id}/attachments",
            post(attachments::upload),
        )
        .layer(DefaultBodyLimit::disable());
    Router::new()
        .merge(upload)
        .route("/api/v1/sessions/{id}/attachments", get(attachments::list))
        .route(
            "/api/v1/sessions/{id}/attachments/{attachment_id}",
            get(attachments::download).delete(attachments::delete),
        )
}
