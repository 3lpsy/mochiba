use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::{providers, removal};
use mochiba_state::Gatehouse;

pub fn providers() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/providers", get(providers::providers))
        .route(
            "/api/v1/providers/{id}",
            get(providers::provider)
                .put(providers::put_provider)
                .delete(removal::delete_provider),
        )
        .route("/api/v1/provider-accounts", get(providers::accounts))
        .route(
            "/api/v1/provider-accounts/{id}",
            get(providers::account)
                .put(providers::put_account)
                .delete(removal::delete_provider_account),
        )
        .route(
            "/api/v1/provider-accounts/{id}/models",
            get(providers::models),
        )
        .route(
            "/api/v1/machines/{id}/sessions-with-provider",
            post(providers::start),
        )
        .route(
            "/api/v1/sessions/{id}/provider",
            get(providers::session_provider),
        )
}
