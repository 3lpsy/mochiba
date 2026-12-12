use super::*;
use axum::{
    Json, Router,
    body::Body,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use futures_util::stream;
use gatehouse_wire::{
    MAX_TTS_AUDIO_BYTES, MAX_TTS_TEXT_CHARS, VoiceSpeakRequest, VoiceSpeechFormat,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsString,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

fn loopback_config(url: &str, token_file: Option<std::path::PathBuf>) -> SpeechConfig {
    SpeechConfig::build(
        url,
        true,
        token_file,
        Some("kokoro-v1"),
        Some("af_heart"),
        Some("af_heart,am_adam"),
        Some("mp3"),
    )
    .unwrap()
}

#[tokio::test]
async fn synthesizes_all_formats_enforces_allowlist_and_omits_absent_speed() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move |Json(body): Json<Value>| {
            let hits = hits_clone.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                let fmt = body["response_format"].as_str().unwrap_or("mp3");
                let (ct, payload): (&'static str, &'static [u8]) = match fmt {
                    "mp3" => ("audio/mpeg; charset=binary", b"ID3-mp3-data"),
                    "opus" => ("audio/ogg", b"OggS-opus-data"),
                    "wav" => ("audio/x-wav", b"RIFF-wav-data"),
                    "webm" => ("audio/webm", b"\x1a\x45\xdf\xa3webm"),
                    _ => ("application/octet-stream", b"bad"),
                };
                assert_eq!(body["model"], "kokoro-v1");
                if body["input"] == "no speed" {
                    assert!(body.get("speed").is_none());
                } else {
                    assert_eq!(body["speed"], 1.25);
                }
                (
                    [(header::CONTENT_TYPE, HeaderValue::from_static(ct))],
                    payload.to_vec(),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let synth = SpeechSynthesizer::new(loopback_config(
        &format!("http://{addr}/v1/audio/speech"),
        None,
    ))
    .unwrap();

    // Disallowed voice is rejected locally before any HTTP call.
    let err = synth
        .synthesize(VoiceSpeakRequest {
            text: "hello".into(),
            voice: Some("unlisted_voice".into()),
            speed: None,
            format: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err, SpeechError::Input);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Oversized text is rejected locally before any HTTP call.
    let err = synth
        .synthesize(VoiceSpeakRequest {
            text: "a".repeat(MAX_TTS_TEXT_CHARS + 1),
            voice: None,
            speed: None,
            format: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err, SpeechError::Input);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    for (fmt, expected_ct, expected_bytes, text, speed) in [
        (None, "audio/mpeg", &b"ID3-mp3-data"[..], "no speed", None),
        (
            Some(VoiceSpeechFormat::Opus),
            "audio/ogg",
            &b"OggS-opus-data"[..],
            "with speed",
            Some(1.25),
        ),
        (
            Some(VoiceSpeechFormat::Wav),
            "audio/wav",
            &b"RIFF-wav-data"[..],
            "with speed",
            Some(1.25),
        ),
        (
            Some(VoiceSpeechFormat::Webm),
            "audio/webm",
            &b"\x1a\x45\xdf\xa3webm"[..],
            "with speed",
            Some(1.25),
        ),
    ] {
        let speech = synth
            .synthesize(VoiceSpeakRequest {
                text: text.into(),
                voice: Some("am_adam".into()),
                speed,
                format: fmt,
            })
            .await
            .unwrap();
        assert_eq!(speech.content_type, expected_ct);
        assert_eq!(speech.bytes, expected_bytes);
    }
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    task.abort();
}

#[tokio::test]
async fn rereads_rotated_bearer_token_file_per_request() {
    let dir = tempfile::tempdir().unwrap();
    let token_path = dir.path().join("tts-token");
    std::fs::write(&token_path, "first-secret-token\n").unwrap();

    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_clone = seen.clone();
    let app = Router::new().route(
        "/v1/audio/speech",
        post(move |request: Request| {
            let seen = seen_clone.clone();
            async move {
                let auth = request
                    .headers()
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                seen.lock().unwrap().push(auth);
                (
                    [(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"))],
                    b"ok-audio".to_vec(),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let synth = SpeechSynthesizer::new(loopback_config(
        &format!("http://{addr}/v1/audio/speech"),
        Some(token_path.clone()),
    ))
    .unwrap();

    let req = || VoiceSpeakRequest {
        text: "hello".into(),
        voice: None,
        speed: None,
        format: None,
    };
    synth.synthesize(req()).await.unwrap();

    // Atomically rotate token on disk without rebuilding SpeechSynthesizer.
    let next_tmp = dir.path().join("tts-token.next");
    std::fs::write(&next_tmp, "second-rotated-token\r\n").unwrap();
    std::fs::rename(&next_tmp, &token_path).unwrap();

    synth.synthesize(req()).await.unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "Bearer first-secret-token".to_owned(),
            "Bearer second-rotated-token".to_owned(),
        ]
    );
    task.abort();
}

fn hostile_tts_router() -> Router {
    let ct_resp = |ct: &'static str, body: &'static [u8]| {
        post(move || async move { ([(header::CONTENT_TYPE, HeaderValue::from_static(ct))], body) })
    };
    Router::new()
        .route("/html", ct_resp("text/html", b"<html>nope</html>"))
        .route("/json", ct_resp("application/json", b"{}"))
        .route("/octet", ct_resp("application/octet-stream", b"raw"))
        .route("/missing-ct", post(async || StatusCode::OK))
        .route("/empty", ct_resp("audio/mpeg", b""))
        .route(
            "/too-large-header",
            post(async || {
                (
                    [(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"))],
                    vec![0u8; MAX_TTS_AUDIO_BYTES + 1],
                )
            }),
        )
        .route(
            "/too-large-stream",
            post(async || {
                let chunk = vec![7u8; 1024 * 1024];
                let body = Body::from_stream(stream::iter(
                    (0..=8).map(move |_| Ok::<_, std::io::Error>(chunk.clone())),
                ));
                (
                    [(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"))],
                    body,
                )
                    .into_response()
            }),
        )
        .route(
            "/redirect",
            post(async || {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, HeaderValue::from_static("/html"))],
                )
            }),
        )
}

#[tokio::test]
async fn rejects_bad_content_types_empty_oversized_and_redirects() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, hostile_tts_router()).await.unwrap();
    });

    let req = || VoiceSpeakRequest {
        text: "check".into(),
        voice: None,
        speed: None,
        format: Some(VoiceSpeechFormat::Mp3),
    };
    for path in [
        "/html",
        "/json",
        "/octet",
        "/missing-ct",
        "/empty",
        "/too-large-header",
        "/too-large-stream",
        "/redirect",
    ] {
        let synth =
            SpeechSynthesizer::new(loopback_config(&format!("http://{addr}{path}"), None)).unwrap();
        let err = synth.synthesize(req()).await.unwrap_err();
        assert_eq!(err, SpeechError::Service, "expected failure for {path}");
    }
    task.abort();
}

#[test]
fn validates_urls_loopback_and_partial_env_config() {
    for bad in [
        "http://example.org/v1/audio/speech",
        "http://127.0.0.1:8880/v1/audio/speech",
        "https://user:pass@tts.example/v1/audio/speech",
        "https://tts.example/v1/audio/speech?key=1",
        "https://tts.example/v1/audio/speech#frag",
    ] {
        assert_eq!(
            SpeechConfig::build(bad, false, None, None, None, None, None),
            Err(SpeechError::Configuration),
            "should reject {bad}"
        );
    }

    for loopback in [
        "http://127.0.0.1:8880/v1/audio/speech",
        "http://localhost:8880/v1/audio/speech",
        "http://[::1]:8880/v1/audio/speech",
    ] {
        assert!(
            SpeechConfig::build(loopback, true, None, None, None, None, None).is_ok(),
            "should allow loopback {loopback}"
        );
    }
    assert_eq!(
        SpeechConfig::build(
            "http://example.org/v1/audio/speech",
            true,
            None,
            None,
            None,
            None,
            None
        ),
        Err(SpeechError::Configuration)
    );

    // Fail-closed partial env configuration.
    let empty_env = HashMap::<&str, &str>::new();
    assert_eq!(
        SpeechConfig::from_env_lookup(|k| empty_env.get(k).map(OsString::from)),
        Ok(None)
    );
    for key in [
        "GATEHOUSE_VOICE_TTS_ALLOW_LOOPBACK",
        "GATEHOUSE_VOICE_TTS_TOKEN_FILE",
        "GATEHOUSE_VOICE_TTS_MODEL",
        "GATEHOUSE_VOICE_TTS_DEFAULT_VOICE",
        "GATEHOUSE_VOICE_TTS_VOICES",
        "GATEHOUSE_VOICE_TTS_FORMAT",
    ] {
        let mut map = HashMap::new();
        map.insert(key, "true");
        assert_eq!(
            SpeechConfig::from_env_lookup(|k| map.get(k).map(OsString::from)),
            Err(SpeechError::Configuration),
            "secondary key {key} without URL must fail closed"
        );
    }
}

#[test]
fn validates_closed_voice_allowlist_invariants() {
    let url = "https://tts.example/v1/audio/speech";
    let both_default = SpeechConfig::build(url, false, None, None, None, None, None).unwrap();
    assert_eq!(both_default.voices(), &["alloy".to_owned()]);
    assert_eq!(both_default.default_voice(), "alloy");

    let default_only =
        SpeechConfig::build(url, false, None, None, Some("af_heart"), None, None).unwrap();
    assert_eq!(default_only.voices(), &["af_heart".to_owned()]);
    assert_eq!(default_only.default_voice(), "af_heart");

    let voices_only = SpeechConfig::build(
        url,
        false,
        None,
        None,
        None,
        Some("af_bella, am_adam"),
        None,
    )
    .unwrap();
    assert_eq!(
        voices_only.voices(),
        &["af_bella".to_owned(), "am_adam".to_owned()]
    );
    assert_eq!(voices_only.default_voice(), "af_bella");

    assert_eq!(
        SpeechConfig::build(
            url,
            false,
            None,
            None,
            Some("other"),
            Some("af_bella,am_adam"),
            None,
        ),
        Err(SpeechError::Configuration)
    );
}

#[tokio::test]
async fn unreadable_or_corrupted_rotated_token_fails_opaquely() {
    let dir = tempfile::tempdir().unwrap();
    let token_path = dir.path().join("secret-tts-token");
    std::fs::write(&token_path, "initial-secret-value\n").unwrap();

    let synth = SpeechSynthesizer::new(loopback_config(
        "http://127.0.0.1:9/v1/audio/speech",
        Some(token_path.clone()),
    ))
    .unwrap();
    let req = || VoiceSpeakRequest {
        text: "hello".into(),
        voice: None,
        speed: None,
        format: None,
    };

    // Corrupted (whitespace/invalid) token fails with opaque SpeechError::Service.
    std::fs::write(&token_path, "   \n").unwrap();
    let err = synth.synthesize(req()).await.unwrap_err();
    assert_eq!(err, SpeechError::Service);
    assert!(!err.to_string().contains("secret-tts-token"));
    assert!(!err.to_string().contains("initial-secret-value"));

    // Deleted/unreadable token file also fails opaquely without leaking path.
    std::fs::remove_file(&token_path).unwrap();
    let err = synth.synthesize(req()).await.unwrap_err();
    assert_eq!(err, SpeechError::Service);
    assert!(!err.to_string().contains("secret-tts-token"));
}
