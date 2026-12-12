use axum::{Router, routing::post};
use mochiba_handlers::accounts;
use mochiba_state::Gatehouse;

pub fn accounts() -> Router<Gatehouse> {
    Router::new().route("/api/v1/login", post(accounts::login))
}
