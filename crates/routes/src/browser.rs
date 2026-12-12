use axum::{
    Router,
    routing::{delete, get, post},
};
use mochiba_handlers::{browser, web_push};
use mochiba_state::Gatehouse;

pub fn browser() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/browser/config", get(browser::config))
        .route("/api/v1/browser/login", post(browser::login))
        .route("/api/v1/browser/me", get(browser::me))
        .route("/api/v1/browser/logout", post(browser::logout))
        .route("/api/v1/browser/push/config", get(web_push::config))
        .route(
            "/api/v1/browser/push/subscriptions",
            get(web_push::list_subscriptions).post(web_push::create_subscription),
        )
        .route(
            "/api/v1/browser/push/subscriptions/{id}",
            delete(web_push::delete_subscription),
        )
        .route("/api/v1/browser/push/test", post(web_push::send_test))
}
