use axum::{
    Router,
    routing::{get, put},
};
use mochiba_handlers::workers;
use mochiba_state::Gatehouse;

pub fn workers() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/worker-templates", get(workers::templates))
        .route(
            "/api/v1/worker-templates/{id}",
            get(workers::template)
                .put(workers::put_template)
                .delete(workers::delete_template),
        )
        .route("/api/v1/worker-leases", get(workers::leases))
        .route(
            "/api/v1/worker-leases/{id}",
            put(workers::request)
                .delete(workers::release)
                .get(workers::lease),
        )
}
