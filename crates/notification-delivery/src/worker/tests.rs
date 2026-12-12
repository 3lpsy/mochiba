use super::{
    NotificationWorker,
    deliver::{current_notification_rule, deliver_notification},
    web_push::{WebPushDelivery, deliver_web_push},
    web_push_enqueue::load_web_push_with_config,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gatehouse_wire::{
    ActorId, EventEnvelope, HarnessEvent, NotificationEvent, NotificationRequest, NotificationRule,
    RequestId, SessionId, SessionStatus, TurnId, WebPushEventKind, WebPushPayload,
};
use notifications::{WebPushService, WebPushSubscriptionRecord, endpoint_hash_hex};
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::SystemRandom,
};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};

struct Len(usize);
impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

struct CapturedPush {
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

async fn spawn_mock_push_server(
    status: &'static str,
    on_request: Option<Arc<dyn Fn() + Send + Sync>>,
) -> (String, Arc<AtomicUsize>, oneshot::Receiver<CapturedPush>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let count_task = count.clone();
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let mut sender = Some(tx);
        while let Ok((mut stream, _)) = listener.accept().await {
            count_task.fetch_add(1, Ordering::SeqCst);
            let captured = read_http_request(&mut stream).await;
            if let Some(hook) = &on_request {
                hook();
            }
            let reply =
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
            if let Some(ch) = sender.take() {
                let _ = ch.send(captured);
            }
        }
    });
    (format!("http://{addr}/push/device-1"), count, rx)
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> CapturedPush {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading mock HTTP headers");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut headers = BTreeMap::new();
    for line in head.lines().skip(1) {
        if let Some((name, val)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), val.trim().to_owned());
        }
    }
    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    CapturedPush { headers, body }
}

fn web_push_service_for_test(dir: &std::path::Path) -> Arc<WebPushService> {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    Arc::new(
        WebPushService::load_or_create(&dir.join("vapid.key"), "mailto:test@example.com".into())
            .unwrap()
            .with_allow_private_for_test(),
    )
}

fn generate_ua_keys() -> (EphemeralPrivateKey, [u8; 65], [u8; 16]) {
    let rng = SystemRandom::new();
    let private = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
    let public: [u8; 65] = private
        .compute_public_key()
        .unwrap()
        .as_ref()
        .try_into()
        .unwrap();
    (private, public, [0x42u8; 16])
}

fn decrypt_aes128gcm(
    ua_private: EphemeralPrivateKey,
    ua_public: &[u8; 65],
    auth_secret: &[u8; 16],
    body: &[u8],
) -> Vec<u8> {
    let salt: [u8; 16] = body[..16].try_into().unwrap();
    let as_public = &body[21..86];
    let mut sealed = body[86..].to_vec();
    let ecdh = agree_ephemeral(
        ua_private,
        &UnparsedPublicKey::new(&ECDH_P256, as_public),
        <[u8]>::to_vec,
    )
    .unwrap();
    let prk_key = Salt::new(HKDF_SHA256, auth_secret).extract(&ecdh);
    let mut ikm = [0u8; 32];
    prk_key
        .expand(
            &[b"WebPush: info\0", ua_public.as_slice(), as_public],
            Len(32),
        )
        .unwrap()
        .fill(&mut ikm)
        .unwrap();
    let prk = Salt::new(HKDF_SHA256, &salt).extract(&ikm);
    let mut cek = [0u8; 16];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16))
        .unwrap()
        .fill(&mut cek)
        .unwrap();
    let mut nonce = [0u8; 12];
    prk.expand(&[b"Content-Encoding: nonce\0"], Len(12))
        .unwrap()
        .fill(&mut nonce)
        .unwrap();
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut sealed,
        )
        .unwrap();
    assert_eq!(plain.last(), Some(&0x02));
    plain[..plain.len() - 1].to_vec()
}

async fn store_subscription(
    server: &mochiba_state::Gatehouse,
    owner: ActorId,
    endpoint: &str,
    ua_public: &[u8; 65],
    auth_secret: &[u8; 16],
) -> WebPushSubscriptionRecord {
    let id = RequestId::new();
    let record = WebPushSubscriptionRecord {
        id,
        owner,
        endpoint: endpoint.to_owned(),
        endpoint_hash: endpoint_hash_hex(endpoint),
        endpoint_host: "127.0.0.1".into(),
        p256dh: URL_SAFE_NO_PAD.encode(ua_public),
        auth: URL_SAFE_NO_PAD.encode(auth_secret),
        label: "Test Browser".into(),
        created_at: 100,
        last_used_at: None,
    };
    server
        .save(
            "web_push_subscriptions",
            &format!("{owner}:{id}"),
            None,
            &record,
        )
        .await
        .unwrap();
    record
}

#[tokio::test]
async fn outbox_claims_once_and_rechecks_owner_access_before_delivery() {
    let (directory, mut server, actor, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    let profile_id = profile.id;
    let session_id = SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;
    let config = directory.path().join("notifications.toml");
    std::fs::write(
        &config,
        "[destinations.alerts]\nurl='https://example.test/topic'\nshared=true\n",
    )
    .unwrap();
    server.notifications = Some(Arc::new(
        notifications::Notifications::load(&config).unwrap(),
    ));
    let rule = NotificationRule {
        destination: "alerts".into(),
        events: [NotificationEvent::TurnCompleted].into(),
        request: NotificationRequest::Ntfy,
    };
    server
        .save(
            "notification_rules",
            &actor.actor_id.to_string(),
            None,
            &vec![rule],
        )
        .await
        .unwrap();
    let event = EventEnvelope {
        session_id,
        sequence: 6,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: Some("private conversation text".into()),
        },
    };
    let changes = server
        .notifications_for(actor.actor_id, &event, false)
        .await
        .unwrap();
    server.store.apply(changes).await.unwrap();
    let row = server
        .store
        .list("notification_outbox", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(!row.value.to_string().contains("private conversation text"));
    let delivery = serde_json::from_value(row.value.clone()).unwrap();
    assert!(
        current_notification_rule(&server, &delivery)
            .await
            .unwrap()
            .is_some()
    );
    let (document, mut user): (_, mochiba_accounts::User) = server
        .document("users", &actor.actor_id.to_string())
        .await
        .unwrap();
    user.principal.is_admin = false;
    user.principal.profiles.insert(profile_id);
    user.principal.targets.clear();
    server
        .save("users", &document.id, Some(document.revision), &user)
        .await
        .unwrap();
    assert!(
        current_notification_rule(&server, &delivery)
            .await
            .unwrap()
            .is_none()
    );
    let (one, two) = tokio::join!(
        deliver_notification(&server, row.clone()),
        deliver_notification(&server, row.clone())
    );
    assert!(one.is_ok() ^ two.is_ok());
    assert!(
        server
            .store
            .get("notification_outbox", &row.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn web_push_enqueues_without_webhook_config_and_deduplicates_terminal_failures() {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    let server = server.with_web_push(web_push_service_for_test(directory.path()));
    assert!(server.notifications.is_none());
    assert!(server.has_notifications());

    let (_, ua_public, auth_secret) = generate_ua_keys();
    let _sub = store_subscription(
        &server,
        actor.actor_id,
        "http://127.0.0.1:9/push",
        &ua_public,
        &auth_secret,
    )
    .await;

    let session_id = SessionId::new();
    let failed_event = EventEnvelope {
        session_id,
        sequence: 10,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::Status {
            status: SessionStatus::Failed,
        },
    };
    let fresh = server
        .notifications_for(actor.actor_id, &failed_event, false)
        .await
        .unwrap();
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].kind, "web_push_outbox");

    // Repeated terminal Status::Failed on an already-terminal session enqueues nothing.
    let duplicate = server
        .notifications_for(actor.actor_id, &failed_event, true)
        .await
        .unwrap();
    assert_eq!(duplicate.len(), 0);
}

#[tokio::test]
async fn web_push_delivers_encrypted_vapid_payload_and_stamps_last_used_at() {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    let server = server.with_web_push(web_push_service_for_test(directory.path()));
    let profile = mochiba_testkit::profile();
    let session_id = SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;
    server
        .save(
            "session_metadata",
            &session_id.to_string(),
            None,
            &serde_json::json!({"title": "Deploy review\n\x07", "archived": false}),
        )
        .await
        .unwrap();

    let (ua_private, ua_public, auth_secret) = generate_ua_keys();
    let (endpoint, count, rx) = spawn_mock_push_server("201 Created", None).await;
    let sub =
        store_subscription(&server, actor.actor_id, &endpoint, &ua_public, &auth_secret).await;

    let event = EventEnvelope {
        session_id,
        sequence: 3,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::ApprovalRequested {
            request_id: RequestId::new(),
            turn_id: Some(TurnId::new()),
            summary: "run_shell".into(),
            details: serde_json::json!({"cmd": "SECRET_TOKEN=super-secret"}),
        },
    };
    let changes = server
        .notifications_for(actor.actor_id, &event, false)
        .await
        .unwrap();
    server.store.apply(changes).await.unwrap();
    let row = server
        .store
        .list("web_push_outbox", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(!row.value.to_string().contains("SECRET_TOKEN"));

    deliver_web_push(&server, row.clone()).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);

    let captured = tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .unwrap()
        .unwrap();
    assert!(
        captured
            .headers
            .get("authorization")
            .unwrap()
            .starts_with("vapid t=")
    );
    assert_eq!(
        captured.headers.get("content-encoding").map(String::as_str),
        Some("aes128gcm")
    );
    assert_eq!(
        captured.headers.get("urgency").map(String::as_str),
        Some("high")
    );
    assert_eq!(
        captured.headers.get("ttl").map(String::as_str),
        Some("3600")
    );

    let plain = decrypt_aes128gcm(ua_private, &ua_public, &auth_secret, &captured.body);
    let text = String::from_utf8(plain).unwrap();
    assert!(!text.contains("SECRET_TOKEN"));
    let payload: WebPushPayload = serde_json::from_str(&text).unwrap();
    assert_eq!(payload.title, "Approval needed");
    assert_eq!(payload.body, "Deploy review");
    assert_eq!(payload.event_type, WebPushEventKind::ApprovalRequested);
    assert_eq!(payload.session_id, Some(session_id));
    assert_eq!(payload.url, format!("/sessions/{session_id}"));

    assert!(
        server
            .store
            .get("web_push_outbox", &row.id)
            .await
            .unwrap()
            .is_none()
    );
    let updated: WebPushSubscriptionRecord = server
        .document(
            "web_push_subscriptions",
            &format!("{}:{}", actor.actor_id, sub.id),
        )
        .await
        .unwrap()
        .1;
    assert!(updated.last_used_at.is_some());
}

#[tokio::test]
async fn web_push_410_prunes_expired_subscription() {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    let server = server.with_web_push(web_push_service_for_test(directory.path()));
    let profile = mochiba_testkit::profile();
    let session_id = SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;

    let (_, ua_public, auth_secret) = generate_ua_keys();
    let (endpoint, _, _rx) = spawn_mock_push_server("410 Gone", None).await;
    let sub =
        store_subscription(&server, actor.actor_id, &endpoint, &ua_public, &auth_secret).await;
    let sub_key = format!("{}:{}", actor.actor_id, sub.id);
    let event = EventEnvelope {
        session_id,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    };
    let changes = server
        .notifications_for(actor.actor_id, &event, false)
        .await
        .unwrap();
    server.store.apply(changes).await.unwrap();
    let row = server
        .store
        .list("web_push_outbox", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    deliver_web_push(&server, row.clone()).await.unwrap();
    assert!(
        server
            .store
            .get("web_push_subscriptions", &sub_key)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        server
            .store
            .get("web_push_outbox", &row.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn web_push_410_preserves_concurrently_rotated_subscription() {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    let server = server.with_web_push(web_push_service_for_test(directory.path()));
    let profile = mochiba_testkit::profile();
    let session_id = SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;

    let server_bg = server.clone();
    let (_, ua_pub2, auth2) = generate_ua_keys();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ep = format!("http://{addr}/push/rotated");
    let sub2 = store_subscription(&server, actor.actor_id, &ep, &ua_pub2, &auth2).await;
    let sub2_key = format!("{}:{}", actor.actor_id, sub2.id);
    let sub2_key_task = sub2_key.clone();
    let mut rotated = sub2.clone();
    rotated.label = "Rotated Device".into();
    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let _ = read_http_request(&mut stream).await;
            // Bump subscription revision concurrently before returning 410 Gone.
            server_bg
                .save("web_push_subscriptions", &sub2_key_task, Some(1), &rotated)
                .await
                .unwrap();
            let reply = "HTTP/1.1 410 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
            let _ = tx.send(());
        }
    });
    let event2 = EventEnvelope {
        session_id,
        sequence: 2,
        emitted_at_unix_ms: 2,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    };
    let changes2 = server
        .notifications_for(actor.actor_id, &event2, false)
        .await
        .unwrap();
    server.store.apply(changes2).await.unwrap();
    let row2 = server
        .store
        .list("web_push_outbox", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    deliver_web_push(&server, row2.clone()).await.unwrap();
    let _ = rx.await;
    let preserved: WebPushSubscriptionRecord = server
        .document("web_push_subscriptions", &sub2_key)
        .await
        .unwrap()
        .1;
    assert_eq!(preserved.label, "Rotated Device");
    assert!(
        server
            .store
            .get("web_push_outbox", &row2.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn web_push_500_retries_with_backoff_and_disabled_user_drops() {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    let server = server.with_web_push(web_push_service_for_test(directory.path()));
    let profile = mochiba_testkit::profile();
    let session_id = SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;

    let (_, ua_public, auth_secret) = generate_ua_keys();
    let (endpoint, count, _rx) = spawn_mock_push_server("500 Internal Server Error", None).await;
    let _sub =
        store_subscription(&server, actor.actor_id, &endpoint, &ua_public, &auth_secret).await;

    let event = EventEnvelope {
        session_id,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: false,
            summary: None,
        },
    };
    let changes = server
        .notifications_for(actor.actor_id, &event, false)
        .await
        .unwrap();
    server.store.apply(changes).await.unwrap();
    let row = server
        .store
        .list("web_push_outbox", 2)
        .await
        .unwrap()
        .pop()
        .unwrap();

    deliver_web_push(&server, row.clone()).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let retried_doc = server
        .store
        .get("web_push_outbox", &row.id)
        .await
        .unwrap()
        .expect("500 must reschedule outbox entry");
    let retried: WebPushDelivery = serde_json::from_value(retried_doc.value).unwrap();
    assert_eq!(retried.attempts, 1);
    assert!(retried.retry_at > mochiba_state::service::now());

    // Disable user and clear retry_at; delivery must drop without contacting push endpoint.
    let (user_doc, mut user): (_, mochiba_accounts::User) = server
        .document("users", &actor.actor_id.to_string())
        .await
        .unwrap();
    user.enabled = false;
    server
        .save("users", &user_doc.id, Some(user_doc.revision), &user)
        .await
        .unwrap();
    let mut ready = retried;
    ready.retry_at = 0;
    server
        .save(
            "web_push_outbox",
            &row.id,
            Some(retried_doc.revision),
            &ready,
        )
        .await
        .unwrap();
    let row_again = server
        .store
        .get("web_push_outbox", &row.id)
        .await
        .unwrap()
        .unwrap();
    deliver_web_push(&server, row_again).await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(
        server
            .store
            .get("web_push_outbox", &row.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn dual_outbox_round_robin_drains_both_queues() {
    let (directory, mut server, actor, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    let session_id = SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;

    let config = directory.path().join("notifications.toml");
    std::fs::write(
        &config,
        "[destinations.alerts]\nurl='https://example.test/topic'\nshared=true\n",
    )
    .unwrap();
    server.notifications = Some(Arc::new(
        notifications::Notifications::load(&config).unwrap(),
    ));
    server = server.with_web_push(web_push_service_for_test(directory.path()));

    let (_, ua_public, auth_secret) = generate_ua_keys();
    let (endpoint, push_count, _rx) = spawn_mock_push_server("201 Created", None).await;
    let _sub =
        store_subscription(&server, actor.actor_id, &endpoint, &ua_public, &auth_secret).await;

    // Enqueue a stale webhook outbox item (no matching rule -> dropped immediately) and a live web push item.
    server
        .save(
            "notification_outbox",
            "stale-webhook-1",
            None,
            &serde_json::json!({
                "owner": actor.actor_id,
                "event": { "event": "turn_completed", "session_id": session_id, "sequence": 1 },
                "destination": "alerts",
                "revision": 99,
                "attempts": 0,
                "retry_at": 0
            }),
        )
        .await
        .unwrap();
    let event = EventEnvelope {
        session_id,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    };
    let changes = server
        .notifications_for(actor.actor_id, &event, false)
        .await
        .unwrap();
    server.store.apply(changes).await.unwrap();

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let worker_server = server.clone();
    let handle = tokio::spawn(async move { worker_server.run_notifications(stop_rx).await });

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let webhooks = server.store.list("notification_outbox", 10).await.unwrap();
            let pushes = server.store.list("web_push_outbox", 10).await.unwrap();
            if webhooks.is_empty() && pushes.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("both outboxes must drain");

    let _ = stop_tx.send(true);
    handle.await.unwrap().unwrap();
    assert_eq!(push_count.load(Ordering::SeqCst), 1);
}

#[test]
fn load_web_push_with_config_validates_flags_subject_and_fallbacks() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

    // Explicit disable flags turn off Web Push without creating a key file.
    for disabled in ["false", "0"] {
        assert!(
            load_web_push_with_config(dir.path(), None, Some(disabled), None, None)
                .unwrap()
                .is_none()
        );
    }
    assert!(!dir.path().join("vapid.key").exists());

    // Invalid enable flag or invalid subject fails closed.
    assert!(load_web_push_with_config(dir.path(), None, Some("maybe"), None, None).is_err());
    assert!(
        load_web_push_with_config(dir.path(), None, Some("true"), None, Some("http://bad"))
            .is_err()
    );

    // HTTPS browser_origin becomes the default VAPID subject; HTTP falls back to mailto:gatehouse@localhost.
    let with_https = load_web_push_with_config(
        dir.path(),
        Some("https://gatehouse.example"),
        None,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(with_https.vapid_subject(), "https://gatehouse.example");

    let with_http = load_web_push_with_config(
        dir.path(),
        Some("http://localhost:8080"),
        Some("1"),
        None,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(with_http.vapid_subject(), "mailto:gatehouse@localhost");
    assert_eq!(with_https.vapid_public_key(), with_http.vapid_public_key());

    // Explicit MOCHIBA_VAPID_SUBJECT overrides browser_origin.
    let explicit = load_web_push_with_config(
        dir.path(),
        Some("https://gatehouse.example"),
        None,
        None,
        Some("mailto:ops@gatehouse.example"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(explicit.vapid_subject(), "mailto:ops@gatehouse.example");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn zero_restart_dynamic_destination_delivers_with_vault_secret_and_cancels_when_disabled() {
    use crate::NotificationDestinations;
    use gatehouse_vault::{Access, CredentialMetadata, Delivery};
    use gatehouse_wire::{
        CredentialOwner, CredentialPurpose, NotificationAuthMode, NotificationDestinationInput,
        NotificationDestinationKind, NotificationMethod,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    let (directory, mut server, actor, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = Arc::new(
        gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("vault.key"))
            .await
            .unwrap(),
    );
    server =
        server
            .with_vault(vault.clone())
            .with_notification_http_policy(
                notifications::NotificationHttpPolicy::for_local_http_test(),
            );
    assert!(
        server.notifications.is_none(),
        "starts with zero static config"
    );

    // Local TCP HTTP listener verifying Bearer auth header & body delivery.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_auth = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let seen_clone = seen_auth.clone();
    let receiver = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            seen_clone.lock().await.push(req);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await;
        }
    });

    let profile = mochiba_testkit::profile();
    let session_id = gatehouse_wire::SessionId::new();
    store_session(&server, actor.actor_id, session_id, profile).await;

    vault
        .put(
            Access {
                actor_id: actor.actor_id,
                is_admin: true,
            },
            CredentialMetadata {
                id: "dyn-notif-cred".into(),
                label: "Dynamic Notif Token".into(),
                owner: CredentialOwner::User(actor.actor_id),
                is_active: true,
                allowed_profiles: vec![],
                allowed_harnesses: vec![],
                allowed_environment_names: vec![],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::Notification,
                    recipient: "live_hook".into(),
                }],
                git: None,
                ai: None,
            },
            orch_runtime::SecretString::new("live-bearer-tok"),
            None,
        )
        .await
        .unwrap();

    let dest_input = NotificationDestinationInput {
        id: "live_hook".into(),
        label: "Live Hook".into(),
        kind: NotificationDestinationKind::Webhook,
        url: format!("http://{addr}/hook"),
        shared: false,
        users: BTreeSet::new(),
        enabled: true,
        credential_id: Some("dyn-notif-cred".into()),
        auth_mode: NotificationAuthMode::Bearer,
        default_headers: BTreeMap::new(),
    };
    let created = server
        .put_notification_destination(&actor, None, dest_input.clone())
        .await
        .unwrap();

    let rule = NotificationRule {
        destination: "live_hook".into(),
        events: [NotificationEvent::TurnCompleted].into(),
        request: NotificationRequest::Http {
            method: NotificationMethod::Post,
            content_type: "application/json".into(),
            headers: BTreeMap::new(),
            body: r#"{"event":"{{event}}"}"#.into(),
        },
    };
    server
        .save(
            "notification_rules",
            &actor.actor_id.to_string(),
            None,
            &vec![rule],
        )
        .await
        .unwrap();

    let event = EventEnvelope {
        session_id,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    };
    let changes = server
        .notifications_for(actor.actor_id, &event, false)
        .await
        .unwrap();
    assert_eq!(changes.len(), 1);
    server.store.apply(changes).await.unwrap();
    let row = server
        .store
        .list("notification_outbox", 5)
        .await
        .unwrap()
        .pop()
        .unwrap();
    deliver_notification(&server, row).await.unwrap();
    let captured = seen_auth.lock().await.clone();
    assert_eq!(captured.len(), 1);
    assert!(
        captured[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer live-bearer-tok"),
        "expected Vault bearer token in dynamic delivery: {}",
        captured[0]
    );

    // Disable destination -> next queued outbox entry cancels immediately without sending!
    let mut disabled = dest_input;
    disabled.enabled = false;
    server
        .put_notification_destination(&actor, created.revision, disabled)
        .await
        .unwrap();
    let event2 = EventEnvelope {
        session_id,
        sequence: 2,
        emitted_at_unix_ms: 2,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    };
    let changes2 = server
        .notifications_for(actor.actor_id, &event2, false)
        .await
        .unwrap();
    server.store.apply(changes2).await.unwrap();
    let row2 = server
        .store
        .list("notification_outbox", 5)
        .await
        .unwrap()
        .pop()
        .unwrap();
    deliver_notification(&server, row2.clone()).await.unwrap();
    assert_eq!(seen_auth.lock().await.len(), 1);
    assert!(
        server
            .store
            .get("notification_outbox", &row2.id)
            .await
            .unwrap()
            .is_none()
    );
    receiver.abort();
}

async fn store_session(
    server: &mochiba_state::Gatehouse,
    owner_id: ActorId,
    id: SessionId,
    profile: mochiba_state::Profile,
) {
    let start = gatehouse_wire::StartSessionEnvelope {
        actor_id: owner_id,
        idempotency_key: gatehouse_wire::CommandId::new(),
        request: gatehouse_wire::StartSessionRequest {
            session_id: id,
            owner_id,
            profile_id: profile.id,
            harness: gatehouse_wire::HarnessKind::Claude,
            workspace: "/workspace/project".into(),
            execution: profile.execution,
            options: gatehouse_wire::HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: std::collections::BTreeSet::new(),
        },
    };
    server
        .save(
            "sessions",
            &id.to_string(),
            None,
            &mochiba_state::SessionRecord {
                id,
                owner_id,
                machine_id: "worker".into(),
                start,
                status: "running".into(),
                last_sequence: 0,
                last_worker_sequence: None,
                started_runtime_epoch: None,
                failure_reason: None,
                credential_requests: Vec::new(),
                profile_credential_requests: Vec::new(),
                remote_assets: Vec::new(),
                remote_asset_credential_requests: Vec::new(),
                external_mcp_servers: Vec::new(),
                external_mcp_credential_requests: Vec::new(),
                inline_catalog_asset_count: 0,
                revocation_pending: false,
                revocation_reason: None,
                pending_network_prompts: std::collections::BTreeSet::new(),
                has_pending_tool_approval: false,
                pre_approval_status: None,
                parent_session_id: None,
                spawn_depth: 0,
                spawned_by_agent: false,
                owner_auth_epoch: None,
                egress_placement: gatehouse_wire::EgressPlacement::default(),
                egress_credential_ids: Vec::new(),
            },
        )
        .await
        .unwrap();
}
