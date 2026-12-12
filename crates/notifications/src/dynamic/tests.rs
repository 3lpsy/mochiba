use super::*;
use crate::{requests::render, ssrf::NotificationHttpPolicy};
use axum::{Router, body::Bytes, extract::State, http::HeaderMap, routing::post};
use gatehouse_wire::{
    NotificationAuthMode, NotificationDestinationKind, NotificationEvent, NotificationMethod,
    NotificationRequest, SessionId, SessionNotification,
};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::Mutex;
use url::Url;

type CapturedSlot = Arc<Mutex<Option<(HeaderMap, Bytes)>>>;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn send_dynamic_signs_exact_wire_bytes_and_blocks_redirects() {
    let captured: CapturedSlot = Arc::default();
    let cap_clone = captured.clone();
    let app = Router::new()
        .route(
            "/hook",
            post(
                |State(slot): State<CapturedSlot>, headers: HeaderMap, body: Bytes| async move {
                    *slot.lock().await = Some((headers, body));
                    axum::http::StatusCode::NO_CONTENT
                },
            ),
        )
        .route(
            "/redirect",
            post(|| async {
                (
                    axum::http::StatusCode::FOUND,
                    [(axum::http::header::LOCATION, "https://example.org/other")],
                )
            }),
        )
        .with_state(cap_clone);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let policy = NotificationHttpPolicy::for_local_http_test();
    let event = SessionNotification {
        event: NotificationEvent::TurnCompleted,
        session_id: SessionId::new(),
        sequence: 7,
    };
    let req = NotificationRequest::Http {
        method: NotificationMethod::Post,
        content_type: "application/json".into(),
        headers: BTreeMap::from([("X-Env".into(), "rule-override".into())]),
        body: r#"{"event":"{{event}}","seq":"{{sequence}}"}"#.into(),
    };
    let defaults = BTreeMap::from([("X-Env".into(), "default-val".into())]);
    let secret = "super-secret-signing-key";
    let url = Url::parse(&format!("http://{addr}/hook")).unwrap();
    let res = send_dynamic(
        &policy,
        DynamicSendParams {
            url: &url,
            kind: NotificationDestinationKind::Webhook,
            auth_mode: &NotificationAuthMode::HmacSha256 {
                header: "X-Mochiba-Sig".into(),
            },
            secret: Some(secret),
            default_headers: &defaults,
            rule_request: &req,
            event,
            idempotency_key: "idem-1",
        },
    )
    .await
    .unwrap();
    assert!(res.delivered);
    assert_eq!(res.status_code, 204);

    let (headers, body) = captured.lock().await.clone().unwrap();
    // HeaderMap::insert prevents duplicate X-Env headers; rule overrides default.
    assert_eq!(headers.get_all("x-env").iter().count(), 1);
    assert_eq!(headers["x-env"], "rule-override");
    let expected_body = render(&req, event).unwrap().body;
    assert_eq!(body.as_ref(), expected_body.as_slice());
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    let expected_sig = format!(
        "sha256={}",
        hex::encode(ring::hmac::sign(&key, &body).as_ref())
    );
    assert_eq!(headers["x-mochiba-sig"], expected_sig);

    // CustomHeader supports secrets longer than 512 bytes (up to 8192 bytes).
    let long_secret = "k".repeat(1024);
    let custom_res = send_dynamic(
        &policy,
        DynamicSendParams {
            url: &url,
            kind: NotificationDestinationKind::Webhook,
            auth_mode: &NotificationAuthMode::CustomHeader {
                header: "X-Api-Secret".into(),
            },
            secret: Some(&long_secret),
            default_headers: &BTreeMap::new(),
            rule_request: &NotificationRequest::Ntfy,
            event,
            idempotency_key: "idem-long",
        },
    )
    .await
    .unwrap();
    assert!(custom_res.delivered);
    let (custom_headers, _) = captured.lock().await.clone().unwrap();
    assert_eq!(custom_headers["x-api-secret"], long_secret.as_str());

    // 302 redirect is NOT followed and reports non-delivered 302.
    let redir_url = Url::parse(&format!("http://{addr}/redirect")).unwrap();
    let redir = send_dynamic(
        &policy,
        DynamicSendParams {
            url: &redir_url,
            kind: NotificationDestinationKind::Webhook,
            auth_mode: &NotificationAuthMode::None,
            secret: None,
            default_headers: &BTreeMap::new(),
            rule_request: &NotificationRequest::Ntfy,
            event,
            idempotency_key: "idem-2",
        },
    )
    .await
    .unwrap();
    assert!(!redir.delivered);
    assert_eq!(redir.status_code, 302);
    task.abort();
}

#[test]
fn notification_ssrf_blocks_private_and_metadata_urls() {
    let strict = NotificationHttpPolicy::default();
    for bad in [
        "http://hooks.example.org/test",
        "https://169.254.169.254/latest/meta-data",
        "https://127.0.0.1/hook",
        "https://0.0.0.1/hook",
        "https://[::1]/hook",
        "https://[64:ff9b::127.0.0.1]/hook",
        "https://localhost./hook",
        "https://hooks.internal./hook",
        "https://user:pass@hooks.example.org/test",
    ] {
        let u = Url::parse(bad).unwrap();
        assert!(
            crate::validate_destination_url(&u, &strict).is_err(),
            "{bad} should fail"
        );
    }
    let ok = Url::parse("https://hooks.example.org/events").unwrap();
    assert!(crate::validate_destination_url(&ok, &strict).is_ok());
}
