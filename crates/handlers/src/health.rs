use axum::{Json, extract::State, http::StatusCode};
use mochiba_state::Gatehouse;
use serde_json::{Value, json};

/// Liveness: answers without touching the database, so a slow database never restarts the pod.
#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn health() -> Json<Value> {
    Json(json!({"ready":true,"version":env!("CARGO_PKG_VERSION")}))
}

/// Readiness: the listener opens only after migrations, so this asks whether the database answers now.
pub async fn ready(State(server): State<Gatehouse>) -> (StatusCode, Json<Value>) {
    let is_ready = server.store.ping().await.is_ok();
    let status = if is_ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(json!({"ready":is_ready,"version":env!("CARGO_PKG_VERSION")})),
    )
}
