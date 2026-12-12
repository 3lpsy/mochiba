use axum::{
    Router,
    routing::{get, post},
};
use mochiba_handlers::voice;
use mochiba_state::Gatehouse;

pub fn voice() -> Router<Gatehouse> {
    Router::new()
        .route(
            "/api/v1/browser/voice",
            get(voice::capabilities).post(voice::transcribe),
        )
        .route("/api/v1/browser/voice/transcribe", post(voice::transcribe))
        .route("/api/v1/browser/voice/speak", post(voice::speak))
}
