use axum::{
    Json,
    extract::Request,
    http::header,
    middleware::Next,
    response::{IntoResponse, Response},
};
use mochiba_state::ServerError;

/// Extractor rejections answer plain text; API clients get the same `{"error"}` body as every
/// other refusal, with the rejection's own status.
pub(crate) async fn json_rejections(request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/v1/");
    let response = next.run(request).await;
    let is_plain = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/plain"));
    if !is_api
        || !response.status().is_client_error()
        || !is_plain
        || response.extensions().get::<ServerError>().is_some()
    {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let message = axum::body::to_bytes(body, 4096).await.map_or_else(
        |_| "invalid request".to_owned(),
        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
    );
    parts.headers.remove(header::CONTENT_TYPE);
    parts.headers.remove(header::CONTENT_LENGTH);
    let json = Json(serde_json::json!({ "error": message })).into_response();
    let (json_parts, json_body) = json.into_parts();
    parts.headers.extend(json_parts.headers);
    Response::from_parts(parts, json_body)
}
