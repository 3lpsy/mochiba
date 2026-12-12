use axum::{Router, routing::get};
use mochiba_handlers_sessions::delegations;
use mochiba_state::Gatehouse;

pub fn delegations() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{id}/delegations",
            get(delegations::list).post(delegations::start),
        )
        .route(
            "/api/v1/sessions/{source}/delegations/{run}/children/{child}/output",
            get(delegations::output),
        )
}
