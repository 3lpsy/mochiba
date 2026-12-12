use axum::{Router, routing::get};
use mochiba_handlers::admin;
use mochiba_state::Gatehouse;

pub fn admin() -> Router<Gatehouse> {
    Router::new().route("/api/v1/admin/{kind}", get(admin::list_admin))
}
