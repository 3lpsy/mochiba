use axum::{Router, routing::get};
use mochiba_handlers::oidc;
use mochiba_state::Gatehouse;

pub fn oidc() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/oidc/start", get(oidc::begin))
        .route("/api/v1/oidc/callback", get(oidc::callback))
        .route(
            "/api/v1/oidc/links",
            get(oidc::read_link).put(oidc::link).delete(oidc::unlink),
        )
}
