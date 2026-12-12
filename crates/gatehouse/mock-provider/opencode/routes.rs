use super::server::Shared;
use super::stream::{events, prompt};
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const BODY_LIMIT: usize = 2 * 1024 * 1024;

pub(super) async fn handle(
    State(server): State<Shared>,
    method: Method,
    uri: Uri,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let presented = headers
        .get(header::AUTHORIZATION)
        .map_or(&b""[..], |value| value.as_bytes());
    if !is_same(presented, server.auth.as_bytes()) {
        let mut response = reply(
            StatusCode::UNAUTHORIZED,
            &json!({"error": "authentication required"}),
        );
        response.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
        return response;
    }
    let path = uri.path();
    let session = format!("/session/{}", server.session);
    if method == Method::GET {
        return match path {
            "/global/health" => reply(
                StatusCode::OK,
                &json!({"healthy": true, "version": "1.17.7"}),
            ),
            "/doc" => reply(
                StatusCode::OK,
                &json!({"openapi": "3.1.0", "paths": paths()}),
            ),
            "/provider" => reply(StatusCode::OK, &providers()),
            "/session/status" => {
                let status = if server.lock().is_busy {
                    "busy"
                } else {
                    "idle"
                };
                let mut sessions = serde_json::Map::new();
                sessions.insert(server.session.clone(), json!({"type": status}));
                reply(StatusCode::OK, &Value::Object(sessions))
            }
            "/event" => events(server),
            _ if path == session => reply(StatusCode::OK, &server.describe_session(&query)),
            _ => reply(StatusCode::NOT_FOUND, &json!({})),
        };
    }
    let Some(body) = (body.len() <= BODY_LIMIT)
        .then(|| {
            if body.is_empty() {
                Ok(json!({}))
            } else {
                serde_json::from_slice::<Value>(&body)
            }
        })
        .and_then(std::result::Result::ok)
    else {
        return reply(StatusCode::BAD_REQUEST, &json!({}));
    };
    match (method, path) {
        (Method::POST, "/session") => reply(StatusCode::OK, &server.describe_session(&query)),
        (Method::POST, _) if path == format!("{session}/prompt_async") => prompt(&server, &body),
        (Method::POST, _) if path == format!("{session}/abort") => {
            server.lock().is_busy = false;
            server.publish("session.idle", json!({}));
            reply(StatusCode::OK, &json!(true))
        }
        (Method::POST, _)
            if (path.starts_with("/permission/") || path.starts_with("/question/"))
                && path.ends_with("/reply") =>
        {
            reply(StatusCode::OK, &json!(true))
        }
        (Method::PATCH, _) if path == session && body["permission"].is_array() => {
            server.lock().permission = body["permission"].clone();
            reply(StatusCode::OK, &server.describe_session(&query))
        }
        (Method::PATCH, _) => reply(StatusCode::BAD_REQUEST, &json!({})),
        _ => reply(StatusCode::NOT_FOUND, &json!({})),
    }
}

fn reply(status: StatusCode, value: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}

fn paths() -> Value {
    let mut paths = json!({});
    for (path, method) in [
        ("/global/health", "get"),
        ("/event", "get"),
        ("/session", "post"),
        ("/session/{sessionID}", "get"),
        ("/session/status", "get"),
        ("/session/{sessionID}/prompt_async", "post"),
        ("/session/{sessionID}/abort", "post"),
        ("/permission/{requestID}/reply", "post"),
        ("/question/{requestID}/reply", "post"),
    ] {
        paths[path][method] = json!({});
    }
    paths["/session/{sessionID}"]["patch"] = json!({"requestBody": {"content": {"application/json": {"schema": {"properties": {"permission": {"type": "array"}}}}}}});
    paths
}

fn providers() -> Value {
    let all: Vec<Value> = ["openai", "gatehouse"]
        .into_iter()
        .map(|id| json!({"id": id, "models": {"fixture-opencode": {"variants": {"low": {}, "high": {}}}}}))
        .collect();
    json!({"connected": ["openai", "gatehouse"], "default": {"openai": "fixture-opencode", "gatehouse": "fixture-opencode"}, "all": all})
}

fn is_same(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}
