use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::skills;
use mochiba_state::Gatehouse;

pub fn skills() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/skills", get(skills::list))
        .route(
            "/api/v1/skills/{id}",
            get(skills::get).put(skills::save).delete(skills::delete),
        )
        .route("/api/v1/skills/{id}/refetch", post(skills::refresh))
        .route("/api/v1/skills/{id}/refresh", post(skills::refresh))
}
