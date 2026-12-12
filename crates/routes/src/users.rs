use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::users;
use mochiba_state::Gatehouse;

pub fn users() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/users", get(users::find).post(users::create_user))
        .route("/api/v1/users/{id}", get(users::read).put(users::update))
        .route("/api/v1/users/{id}/password", post(users::password))
}
