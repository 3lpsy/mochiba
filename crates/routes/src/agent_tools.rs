use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{delete, get, post},
};
use mochiba_handlers::agent_tools;
use mochiba_state::Gatehouse;

pub fn agent_tools() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/sessions/{id}/agent-tools",
            get(agent_tools::session_agent_tools).patch(agent_tools::update_session_agent_tools),
        )
        .route(
            "/api/v1/sessions/{id}/agent-tools/grants",
            get(agent_tools::list_session_grants).post(agent_tools::create_session_grant),
        )
        .route(
            "/api/v1/sessions/{id}/agent-tools/grants/{target}",
            delete(agent_tools::revoke_session_grant),
        )
        .route(
            "/api/v1/sessions/{id}/agent-tools/children",
            get(agent_tools::session_children),
        )
        .route(
            "/api/v1/sessions/{id}/agent-tools/audit",
            get(agent_tools::session_audit),
        )
        .route(
            "/api/v1/agent-tools/grants",
            get(agent_tools::list_active_grants),
        )
        .route(
            "/api/v1/agent-tools/rpc",
            post(agent_tools::rpc).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/v1/agent-tools/refresh",
            post(agent_tools::refresh_token).layer(DefaultBodyLimit::max(16 * 1024)),
        )
}
