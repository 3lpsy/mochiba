use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::mcp_servers;
use mochiba_state::Gatehouse;

pub fn mcp_servers() -> Router<Gatehouse> {
    Router::new()
        .route("/api/v1/mcp-servers", get(mcp_servers::list))
        .route(
            "/api/v1/mcp-servers/{id}",
            get(mcp_servers::get)
                .put(mcp_servers::put)
                .delete(mcp_servers::delete),
        )
        .route(
            "/api/v1/mcp-servers/{id}/approve",
            post(mcp_servers::approve),
        )
}
