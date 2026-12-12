use axum::{
    Router,
    body::Body,
    http::{HeaderValue, Request, StatusCode, header},
    routing::post,
};
use http_body_util::BodyExt;
use mochiba_state::voice::VoiceService;
use mochiba_testkit::{fixture, send};
use mochiba_transcription::{SpeechConfig, SpeechSynthesizer};
use serde_json::json;
use tower::ServiceExt;

async fn send_bytes(
    router: Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: serde_json::Value,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "control.example")
        .header(header::CONTENT_TYPE, "application/json");
    for (key, value) in headers {
        request = request.header(*key, *value);
    }
    let response = router
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn csrf_token(router: Router, cookie: &str) -> String {
    let (_, _, me) = send(
        router,
        "GET",
        "/api/v1/browser/me",
        &[("cookie", cookie)],
        json!(null),
    )
    .await;
    me["csrf_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn requires_browser_login_and_csrf_before_accepting_audio() {
    let (_dir, server, _, token) = fixture().await;
    let router = mochiba_router::router(server);
    let path = "/api/v1/browser/voice";
    let clip = json!({"format":"webm", "audio_base64":"AA=="});
    let cookie = format!("gh_session={token}");

    assert_eq!(
        send(router.clone(), "GET", path, &[], json!(null)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, _, capability) = send(
        router.clone(),
        "GET",
        path,
        &[("cookie", &cookie)],
        json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        capability,
        json!({
            "server_transcription": false,
            "server_tts": false,
            "tts_voices": [],
            "default_tts_voice": null,
            "conversation_mode": true,
        })
    );
    for transcribe_path in [path, "/api/v1/browser/voice/transcribe"] {
        assert_eq!(
            send(router.clone(), "POST", transcribe_path, &[], clip.clone())
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
        let (status, _, _) = send(
            router.clone(),
            "POST",
            transcribe_path,
            &[("cookie", &cookie), ("origin", "https://control.example")],
            clip.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn unconfigured_speak_requires_auth_csrf_and_returns_not_found() {
    let (_dir, server, _, token) = fixture().await;
    let router = mochiba_router::router(server);
    let cookie = format!("gh_session={token}");
    let csrf = csrf_token(router.clone(), &cookie).await;
    let body = json!({"text":"hello"});

    assert_eq!(
        send(
            router.clone(),
            "POST",
            "/api/v1/browser/voice/speak",
            &[],
            body.clone()
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(
            router.clone(),
            "POST",
            "/api/v1/browser/voice/speak",
            &[("cookie", &cookie), ("origin", "https://control.example")],
            body.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(
            router,
            "POST",
            "/api/v1/browser/voice/speak",
            &[
                ("cookie", &cookie),
                ("origin", "https://control.example"),
                ("x-csrf-token", &csrf),
            ],
            body
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

async fn spawn_mock_tts() -> (SpeechSynthesizer, tokio::task::JoinHandle<()>) {
    let upstream = Router::new().route(
        "/v1/audio/speech",
        post(async || {
            (
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("audio/mpeg; charset=binary"),
                )],
                b"ID3-synth-bytes".to_vec(),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let synth = SpeechSynthesizer::new(
        SpeechConfig::build(
            &format!("http://{addr}/v1/audio/speech"),
            true,
            None,
            Some("kokoro"),
            Some("af_heart"),
            Some("af_heart,am_adam"),
            Some("mp3"),
        )
        .unwrap(),
    )
    .unwrap();
    (synth, task)
}

#[tokio::test]
async fn speak_enforces_validation_and_returns_hardened_audio_response() {
    let (synth, task) = spawn_mock_tts().await;

    let (_dir, server, _, token) = fixture().await;
    let router = mochiba_router::router(server.with_voice_service(VoiceService::new(
        None,
        Some(synth),
        true,
    )));
    let cookie = format!("gh_session={token}");
    let csrf = csrf_token(router.clone(), &cookie).await;

    let (status, _, caps) = send(
        router.clone(),
        "GET",
        "/api/v1/browser/voice",
        &[("cookie", &cookie)],
        json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(caps["server_tts"], true);
    assert_eq!(caps["tts_voices"], json!(["af_heart", "am_adam"]));
    assert_eq!(caps["default_tts_voice"], "af_heart");

    let auth_headers = [
        ("cookie", cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", csrf.as_str()),
    ];
    let bad_origin = [
        ("cookie", cookie.as_str()),
        ("origin", "https://evil.example"),
        ("x-csrf-token", csrf.as_str()),
    ];
    assert_eq!(
        send_bytes(
            router.clone(),
            "POST",
            "/api/v1/browser/voice/speak",
            &bad_origin,
            json!({"text":"hi"}),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for invalid in [
        json!({"text":"hi","voice":"not_allowed"}),
        json!({"text": "x".repeat(5000)}),
    ] {
        assert_eq!(
            send_bytes(
                router.clone(),
                "POST",
                "/api/v1/browser/voice/speak",
                &auth_headers,
                invalid,
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }

    let (status, headers, bytes) = send_bytes(
        router,
        "POST",
        "/api/v1/browser/voice/speak",
        &auth_headers,
        json!({"text":"Build passed.","voice":"am_adam","speed":1.1}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "audio/mpeg");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(bytes, b"ID3-synth-bytes");
    task.abort();
}

#[tokio::test]
async fn speak_rejects_api_bearer_tokens() {
    let (synth, task) = spawn_mock_tts().await;
    let (_dir, server, _, token) = fixture().await;
    let router = mochiba_router::router(server.with_voice_service(VoiceService::new(
        None,
        Some(synth),
        true,
    )));
    let bearer = format!("Bearer {token}");
    let (status, _, _) = send_bytes(
        router,
        "POST",
        "/api/v1/browser/voice/speak",
        &[("authorization", bearer.as_str())],
        json!({"text":"hi"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    task.abort();
}

#[tokio::test]
async fn speak_enforces_per_user_concurrency_limit() {
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let arrived = std::sync::Arc::new(tokio::sync::Barrier::new(3));
    let (rel_clone, arr_clone) = (release.clone(), arrived.clone());
    let upstream = Router::new().route(
        "/v1/audio/speech",
        post(move || {
            let (rel, arr) = (rel_clone.clone(), arr_clone.clone());
            async move {
                arr.wait().await;
                rel.notified().await;
                (
                    [(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"))],
                    b"ID3-ok".to_vec(),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

    let synth = SpeechSynthesizer::new(
        SpeechConfig::build(
            &format!("http://{addr}/v1/audio/speech"),
            true,
            None,
            Some("kokoro"),
            Some("af_heart"),
            Some("af_heart"),
            Some("mp3"),
        )
        .unwrap(),
    )
    .unwrap();
    let (_dir, server, _, token) = fixture().await;
    let router = mochiba_router::router(server.with_voice_service(VoiceService::new(
        None,
        Some(synth),
        true,
    )));
    let cookie = format!("gh_session={token}");
    let csrf = csrf_token(router.clone(), &cookie).await;
    let spawn_speak = |text: &'static str| {
        let (r, c, x) = (router.clone(), cookie.clone(), csrf.clone());
        tokio::spawn(async move {
            send_bytes(
                r,
                "POST",
                "/api/v1/browser/voice/speak",
                &[
                    ("cookie", c.as_str()),
                    ("origin", "https://control.example"),
                    ("x-csrf-token", x.as_str()),
                ],
                json!({"text": text}),
            )
            .await
            .0
        })
    };
    let (req1, req2) = (spawn_speak("one"), spawn_speak("two"));
    arrived.wait().await;
    assert_eq!(spawn_speak("three").await.unwrap(), StatusCode::CONFLICT);
    release.notify_waiters();
    assert_eq!(req1.await.unwrap(), StatusCode::OK);
    assert_eq!(req2.await.unwrap(), StatusCode::OK);
    task.abort();
}
