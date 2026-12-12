use axum::{
    Router,
    routing::{get, post, put},
};
use mochiba_handlers::{removal, vault};
use mochiba_state::Gatehouse;

pub fn teams() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/teams", post(vault::create_team).get(vault::teams))
        .route("/api/v1/teams/{id}/members", put(vault::members))
        .route(
            "/api/v1/teams/{id}",
            get(vault::team)
                .put(vault::update_team)
                .delete(removal::delete_team),
        )
}
