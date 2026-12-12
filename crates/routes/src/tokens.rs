use axum::{
    Router,
    routing::{delete, get},
};
use mochiba_handlers::tokens;
use mochiba_state::Gatehouse;

pub fn tokens() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/tokens",
            get(tokens::list).post(tokens::issue_token),
        )
        .route("/api/v1/tokens/{id}", delete(tokens::revoke_token))
}
