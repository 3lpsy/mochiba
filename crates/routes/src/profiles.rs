use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::{profiles, removal};
use mochiba_state::Gatehouse;

pub fn profiles() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/profiles/{id}",
            get(profiles::profile)
                .put(profiles::put_profile)
                .delete(removal::delete_profile),
        )
        .route(
            "/api/v1/profiles/{id}/duplicate",
            post(profiles::duplicate_profile),
        )
}
