use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::notifications;
use mochiba_state::Gatehouse;

pub fn notifications() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/me/notifications",
            get(notifications::read).put(notifications::write),
        )
        .route(
            "/api/v1/notification-destinations",
            get(notifications::list_destinations),
        )
        .route(
            "/api/v1/notification-destinations/{id}",
            get(notifications::get_destination)
                .put(notifications::put_destination)
                .delete(notifications::delete_destination),
        )
        .route(
            "/api/v1/notification-destinations/{id}/test",
            post(notifications::test_destination),
        )
}
