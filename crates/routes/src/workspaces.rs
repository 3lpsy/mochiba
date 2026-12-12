use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::workspaces;
use mochiba_state::Gatehouse;

pub fn workspaces() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/workspaces", get(workspaces::list))
        .route(
            "/api/v1/workspaces/clone",
            post(workspaces::clone_workspace),
        )
        .route("/api/v1/workspaces/{id}/support", get(workspaces::support))
        .route(
            "/api/v1/workspaces/{id}/git-support",
            get(workspaces::support),
        )
        .route(
            "/api/v1/workspaces/{id}/worktrees",
            post(workspaces::create),
        )
        .route("/api/v1/workspaces/{id}/sessions", post(workspaces::start))
        .route(
            "/api/v1/workspaces/{id}/placement",
            get(workspaces::placement),
        )
        .route(
            "/api/v1/sessions/{id}/workspace",
            get(workspaces::session_workspace),
        )
        .route(
            "/api/v1/workspaces/{id}",
            get(workspaces::get_one)
                .put(workspaces::put)
                .delete(workspaces::delete),
        )
        .route("/api/v1/workspaces/{id}/promote", post(workspaces::promote))
}
