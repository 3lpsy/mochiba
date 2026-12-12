use axum::{Router, extract::DefaultBodyLimit};
use mochiba_state::{Gatehouse, ServerError};

pub fn router(server: Gatehouse) -> Router {
    let routes = Router::new()
        .merge(mochiba_routes::accounts())
        .merge(mochiba_routes::admin())
        .merge(mochiba_routes::agent_tools())
        .merge(mochiba_routes::attachments())
        .merge(mochiba_routes::browser())
        .merge(mochiba_routes::catalog())
        .merge(mochiba_routes::checkpoints())
        .merge(mochiba_routes::conversations())
        .merge(mochiba_routes::credentials())
        .merge(mochiba_routes::delegations())
        .merge(mochiba_routes::editor())
        .merge(mochiba_routes::enrollment())
        .merge(mochiba_routes::filesystem())
        .merge(mochiba_routes::followups())
        .merge(mochiba_routes::goals())
        .merge(mochiba_routes::health())
        .merge(mochiba_routes::images())
        .merge(mochiba_routes::machines())
        .merge(mochiba_routes::mcp_servers())
        .merge(mochiba_routes::me())
        .merge(mochiba_routes::messages())
        .merge(mochiba_routes::networking())
        .merge(mochiba_routes::notifications())
        .merge(mochiba_routes::oidc())
        .merge(mochiba_routes::preview())
        .merge(mochiba_routes::profiles())
        .merge(mochiba_routes::providers())
        .merge(mochiba_routes::pwa())
        .merge(mochiba_routes::sessions())
        .merge(mochiba_routes::skills())
        .merge(mochiba_routes::source_control())
        .merge(mochiba_routes::teams())
        .merge(mochiba_routes::terminal())
        .merge(mochiba_routes::tokens())
        .merge(mochiba_routes::usage())
        .merge(mochiba_routes::users())
        .merge(mochiba_routes::voice())
        .merge(mochiba_routes::workers())
        .merge(mochiba_routes::workflows())
        .merge(mochiba_routes::workspaces())
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(axum::middleware::from_fn(crate::rejection::json_rejections))
        .layer(axum::middleware::from_fn_with_state(
            server.clone(),
            crate::protect::protect,
        ))
        .layer(axum::middleware::map_response(private_response));
    traced(routes, server.is_tracing_enabled).with_state(server)
}

/// The request log and the server span every listener's routes share.
fn traced(routes: Router<Gatehouse>, is_tracing_enabled: bool) -> Router<Gatehouse> {
    routes
        .layer(axum::middleware::from_fn(crate::logging::request_log))
        .layer(axum::middleware::from_fn_with_state(
            is_tracing_enabled,
            gatehouse_telemetry::trace_request,
        ))
}

async fn private_response(mut response: axum::response::Response) -> axum::response::Response {
    response
        .headers_mut()
        .entry(axum::http::header::CACHE_CONTROL)
        .or_insert(axum::http::HeaderValue::from_static("no-store"));
    response
}

pub fn editor_router(server: Gatehouse) -> Result<Router, ServerError> {
    if server.editor_origin().is_none() || server.browser_origin().is_none() {
        return Err(ServerError::Invalid);
    }
    let is_tracing_enabled = server.is_tracing_enabled;
    Ok(traced(mochiba_routes::editor_proxy(), is_tracing_enabled).with_state(server))
}

pub fn preview_router(server: Gatehouse) -> Result<Router, ServerError> {
    if server.preview_origin().is_none() || server.browser_origin().is_none() {
        return Err(ServerError::Invalid);
    }
    let is_tracing_enabled = server.is_tracing_enabled;
    Ok(traced(mochiba_routes::preview_proxy(), is_tracing_enabled).with_state(server))
}
