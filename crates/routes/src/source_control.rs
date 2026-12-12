use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::source_control;
use mochiba_state::Gatehouse;

pub fn source_control() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/git-connections",
            get(source_control::list_connections),
        )
        .route(
            "/api/v1/git-connections/{id}",
            get(source_control::get_connection)
                .put(source_control::put_connection)
                .delete(source_control::delete_connection),
        )
        .route(
            "/api/v1/sessions/{id}/source-control/publish",
            post(source_control::publish),
        )
        .route(
            "/api/v1/sessions/{id}/git/pulls/{number}/summary",
            get(source_control::summary),
        )
        .route(
            "/api/v1/sessions/{id}/git/pulls",
            get(source_control::pulls),
        )
        .route(
            "/api/v1/sessions/{id}/git/pulls/{number}",
            get(source_control::review),
        )
        .route(
            "/api/v1/sessions/{id}/git/actions",
            post(source_control::submit),
        )
}
