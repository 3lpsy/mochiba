use axum::{
    extract::{Request, State},
    http::{Method, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use mochiba_extractors::{
    browser::{ensure_csrf, ensure_origin, reject},
    cookie_token,
};
use mochiba_state::{Gatehouse, ServerError};

pub(crate) async fn protect(
    State(server): State<Gatehouse>,
    request: Request,
    next: Next,
) -> Response {
    // Reject inbound webhook triggers carrying a browser session cookie to block CSRF.
    if request.uri().path().starts_with("/api/v1/webhooks/")
        && cookie_token(request.headers()).is_ok()
    {
        return ServerError::Forbidden.into_response();
    }
    let safe = matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    if !safe
        && request.uri().path() != "/api/v1/browser/login"
        && (!request.headers().contains_key(header::AUTHORIZATION)
            || request.uri().path().starts_with("/api/v1/browser/"))
        && let Ok(token) = cookie_token(request.headers())
    {
        let result = (|| {
            ensure_origin(&server, request.headers())?;
            ensure_csrf(request.headers(), token).map_err(reject)
        })();
        if let Err(error) = result {
            return error.into_response();
        }
    }
    next.run(request).await
}
