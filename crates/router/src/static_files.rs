use axum::{Router, http::StatusCode};
use mochiba_state::{Gatehouse, ServerError};
use std::path::Path;
use tower_http::services::{ServeDir, ServeFile};

/// Serve a prebuilt SPA alongside the API; API misses never return the HTML shell.
pub fn router_with_public(server: Gatehouse, directory: &Path) -> Result<Router, ServerError> {
    if !directory.is_absolute() || !directory.join("index.html").is_file() {
        return Err(ServerError::Invalid);
    }
    let assets = ServeDir::new(directory).fallback(ServeFile::new(directory.join("index.html")));
    let assets = Router::new()
        .fallback_service(assets)
        .layer(axum::middleware::map_response(revalidate_assets));
    Ok(crate::router(server)
        .route(
            "/api/{*path}",
            axum::routing::any(|| async { StatusCode::NOT_FOUND }),
        )
        .fallback_service(assets))
}

async fn revalidate_assets(mut response: axum::response::Response) -> axum::response::Response {
    // Fixed asset names must revalidate when a newer server replaces the UI bundle.
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache, max-age=0, must-revalidate"),
    );
    response
}
