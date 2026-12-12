use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post, put},
};
use mochiba_handlers::workflows;
use mochiba_state::Gatehouse;

pub fn workflows() -> Router<Gatehouse> {
    let webhook_trigger = Router::new()
        .route(
            "/api/v1/webhooks/workflows/{workflow_id}",
            post(workflows::trigger_webhook),
        )
        .layer(DefaultBodyLimit::max(64 * 1024));

    Router::new()
        .route("/api/v1/workflows", get(workflows::list))
        .route("/api/v1/workflows/enabled", get(workflows::enabled))
        .route(
            "/api/v1/workflows/{id}",
            get(workflows::get)
                .put(workflows::save)
                .delete(workflows::delete),
        )
        .route("/api/v1/workflows/{id}/pause", put(workflows::pause))
        .route("/api/v1/workflows/{id}/archive", put(workflows::archive))
        .route("/api/v1/workflows/{id}/runs", get(workflows::runs))
        .route(
            "/api/v1/workflows/{id}/runs/{run}",
            put(workflows::start).delete(workflows::cancel),
        )
        .route(
            "/api/v1/workflows/{id}/webhook",
            get(workflows::get_webhook)
                .post(workflows::enable_webhook)
                .delete(workflows::disable_webhook),
        )
        .route(
            "/api/v1/workflows/{id}/webhook/rotate",
            post(workflows::rotate_webhook),
        )
        .route(
            "/api/v1/workflows/{id}/webhook/deliveries",
            get(workflows::webhook_deliveries),
        )
        .merge(webhook_trigger)
}
