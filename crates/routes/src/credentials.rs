use axum::{
    Router,
    routing::{get, post, put},
};
use mochiba_handlers::{removal, vault, vault_audit};
use mochiba_state::Gatehouse;

pub fn credentials() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/audit/credentials", get(vault_audit::list))
        .route("/api/v1/credentials", get(vault::list))
        .route("/api/v1/secret-sources", get(vault::sources))
        .route(
            "/api/v1/credentials/{id}",
            put(vault::store)
                .get(vault::metadata)
                .delete(removal::delete_credential),
        )
        .route(
            "/api/v1/credentials/{id}/grants",
            post(vault::grant).get(vault::grants),
        )
        .route("/api/v1/credentials/{id}/active", post(vault::active))
        .route(
            "/api/v1/credentials/{id}/metadata",
            put(vault::update_metadata),
        )
}
