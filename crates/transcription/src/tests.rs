use super::*;
use axum::{Router, extract::Request, routing::post};
use base64::{Engine, engine::general_purpose::STANDARD};
use gatehouse_wire::{MAX_TRANSCRIPT_BYTES, VoiceClip, VoiceFormat};

#[tokio::test]
async fn returns_only_the_bounded_transcript_from_the_configured_service() {
    let upstream = Router::new()
        .route(
            "/audio/transcriptions",
            post(async |request: Request| {
                assert!(
                    request.headers()["content-type"]
                        .to_str()
                        .unwrap()
                        .starts_with("multipart/form-data; boundary=")
                );
                let body = axum::body::to_bytes(request.into_body(), 2048)
                    .await
                    .unwrap();
                let fields = String::from_utf8_lossy(&body);
                assert!(fields.contains("name=\"file\"; filename=\"recording.webm\""));
                assert!(fields.contains("name=\"model\"\r\n\r\nfixture"));
                r#"{"text":"Review the latest change."}"#
            }),
        )
        .route(
            "/large",
            post(async || "x".repeat(MAX_TRANSCRIPT_BYTES * 8)),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let mut service = Transcriber::new(
        "https://speech.example/audio/transcriptions",
        "fixture",
        None,
    )
    .unwrap();
    service.endpoint = format!("http://{address}/audio/transcriptions")
        .parse()
        .unwrap();
    let clip = || VoiceClip {
        format: VoiceFormat::Webm,
        audio_base64: STANDARD.encode([0x1a, 0x45, 0xdf, 0xa3, 0x01]),
    };
    assert_eq!(
        service.transcribe(clip()).await.unwrap().text,
        "Review the latest change."
    );
    service.endpoint.set_path("/large");
    assert!(matches!(
        service.transcribe(clip()).await,
        Err(TranscriptionError::Service)
    ));
    assert!(matches!(
        service
            .transcribe(VoiceClip {
                format: VoiceFormat::Mp4,
                ..clip()
            })
            .await,
        Err(TranscriptionError::Recording)
    ));
    task.abort();
}

#[test]
fn rejects_plaintext_and_embedded_credentials() {
    for url in [
        "http://example.org/transcribe",
        "https://token@example.org/transcribe",
        "https://example.org/transcribe?key=secret",
    ] {
        assert!(matches!(
            Transcriber::new(url, "model", None),
            Err(TranscriptionError::Configuration)
        ));
    }
}
