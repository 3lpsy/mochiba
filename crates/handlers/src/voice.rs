use axum::{
    Json,
    extract::State,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use gatehouse_wire::{VoiceCapabilities, VoiceClip, VoiceSpeakRequest, VoiceTranscript};
use mochiba_extractors::BrowserActor;
use mochiba_state::{Gatehouse, ServerError};

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn capabilities(
    State(server): State<Gatehouse>,
    _: BrowserActor,
) -> Result<Json<VoiceCapabilities>, ServerError> {
    Ok(Json(server.voice.capabilities()))
}

pub async fn transcribe(
    State(server): State<Gatehouse>,
    BrowserActor(user): BrowserActor,
    Json(clip): Json<VoiceClip>,
) -> Result<Json<VoiceTranscript>, ServerError> {
    server.voice.transcribe(user.actor_id, clip).await.map(Json)
}

pub async fn speak(
    State(server): State<Gatehouse>,
    BrowserActor(user): BrowserActor,
    Json(request): Json<VoiceSpeakRequest>,
) -> Result<Response, ServerError> {
    let speech = server.voice.speak(user.actor_id, request).await?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(speech.content_type),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        speech.bytes,
    )
        .into_response())
}
