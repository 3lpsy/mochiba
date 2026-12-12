use crate::conversation::workflow_fixture;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{ActorId, RequestId};
use http_body_util::BodyExt;
use mochiba_accounts::{ApiTokens, CreateUser, IssueToken, UserAccounts};
use mochiba_state::{Gatehouse, Principal, now};
use mochiba_workflows::{
    WorkflowDefinitions, WorkflowScheduler, WorkflowWebhookManagement, WorkflowWebhookSweep,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use wire_workflows::{
    SaveWorkflow, Schedule, Workflow, WorkflowDefinition, WorkflowPage, WorkflowTarget,
    WorkflowTrigger, WorkflowWebhookConfig, WorkflowWebhookDelivery, WorkflowWebhookSecretResponse,
    WorkflowWebhookTriggerResponse,
};

async fn http_call(
    app: &Router,
    method: &str,
    path: &str,
    headers: Vec<(&str, String)>,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    http_call_with_peer(app, method, path, headers, body, None).await
}

async fn http_call_with_peer(
    app: &Router,
    method: &str,
    path: &str,
    headers: Vec<(&str, String)>,
    body: Vec<u8>,
    peer: Option<std::net::SocketAddr>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        builder = builder.header(k, v);
    }
    let mut req = builder.body(Body::from(body)).unwrap();
    if let Some(addr) = peer {
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));
    }
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

fn sign_hmac(secret: &str, body: &[u8]) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    format!(
        "sha256={}",
        hex::encode(ring::hmac::sign(&key, body).as_ref())
    )
}

#[tokio::test]
async fn cron_schedule_coalesces_and_unpause_advances_stale_next_at() {
    let (_dir, server, actor, start, _) = workflow_fixture().await;
    let id = RequestId::new();
    let def = WorkflowDefinition {
        name: "Cron check".into(),
        source_session: start.request.session_id,
        target: WorkflowTarget::Thread,
        steps: vec!["Check repo".into()],
        schedule: Some(Schedule {
            start_at: 0,
            interval_seconds: None,
            cron: Some("*/5 * * * *".into()),
            timezone: Some("Etc/GMT+5".into()),
        }),
    };
    let saved = server
        .save_workflow(
            &actor,
            id,
            SaveWorkflow {
                revision: None,
                definition: def,
            },
        )
        .await
        .unwrap();
    let initial_next = saved.next_at.expect("cron sets initial next_at");
    assert!(initial_next > now());

    // Pause, rewrite stored next_at to a stale past timestamp, then unpause:
    // resuming must advance next_at to a future slot rather than firing off-schedule!
    server.pause_workflow(&actor, id, true).await.unwrap();
    let key = format!("{}-{id}", actor.actor_id);
    let doc = server.store.get("workflows", &key).await.unwrap().unwrap();
    let mut val = doc.value.clone();
    val["next_at"] = json!(now().saturating_sub(600));
    server
        .save("workflows", &key, Some(doc.revision), &val)
        .await
        .unwrap();

    let resumed = server.pause_workflow(&actor, id, false).await.unwrap();
    assert!(!resumed.is_paused);
    assert!(
        resumed.next_at.unwrap() > now(),
        "unpausing paused cron workflow must advance stale next_at into the future"
    );
    // Advance immediately should NOT start a run since next_at is in the future.
    server
        .advance_workflow(mochiba_workflows::Job {
            owner: actor.actor_id,
            workflow: id,
        })
        .await
        .unwrap();
    let runs = server.workflow_runs(&actor, id, None).await.unwrap();
    assert_eq!(runs.items.len(), 0);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn webhook_lifecycle_auth_csrf_limits_dedup_templates_and_cross_user_isolation() {
    let (_dir, server, actor_a, start_a, _) = workflow_fixture().await;
    let token_a = server
        .issue_token(
            &actor_a,
            IssueToken {
                principal: actor_a.clone(),
                expires_at: now() + 3600,
            },
        )
        .await
        .unwrap();

    // Create User B with their own source session to test cross-user workflow_id collision!
    let actor_b = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [start_a.request.profile_id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &actor_a,
            CreateUser {
                principal: actor_b.clone(),
                username: "bob".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let mut start_b = start_a.clone();
    start_b.actor_id = actor_b.actor_id;
    start_b.request.owner_id = actor_b.actor_id;
    start_b.request.session_id = gatehouse_wire::SessionId::new();
    let mut session_b = server
        .document::<mochiba_state::SessionRecord>(
            "sessions",
            &start_a.request.session_id.to_string(),
        )
        .await
        .unwrap()
        .1;
    session_b.id = start_b.request.session_id;
    session_b.owner_id = actor_b.actor_id;
    session_b.start = start_b.clone();
    server
        .save("sessions", &session_b.id.to_string(), None, &session_b)
        .await
        .unwrap();

    let wf_id = RequestId::new();
    let def_a = WorkflowDefinition {
        name: "Deploy hook".into(),
        source_session: start_a.request.session_id,
        target: WorkflowTarget::Thread,
        steps: vec!["Event={{webhook.event}} Repo={{webhook.json.repo.name}}".into()],
        schedule: None,
    };
    server
        .save_workflow(
            &actor_a,
            wf_id,
            SaveWorkflow {
                revision: None,
                definition: def_a.clone(),
            },
        )
        .await
        .unwrap();

    // User B saves a workflow with the exact same UUID wf_id!
    let def_b = WorkflowDefinition {
        name: "User B hook".into(),
        source_session: start_b.request.session_id,
        target: WorkflowTarget::Thread,
        steps: vec!["User B step".into()],
        schedule: None,
    };
    server
        .save_workflow(
            &actor_b,
            wf_id,
            SaveWorkflow {
                revision: None,
                definition: def_b,
            },
        )
        .await
        .unwrap();

    let app = mochiba_router::router(server.clone());

    // Actor A enables webhook -> gets secret once and list shows has_webhook == true.
    let (st, val) = http_call(
        &app,
        "POST",
        &format!("/api/v1/workflows/{wf_id}/webhook"),
        vec![("authorization", format!("Bearer {token_a}"))],
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let enabled: WorkflowWebhookSecretResponse = serde_json::from_value(val).unwrap();
    assert!(enabled.secret.starts_with("mch_whsec_"));
    assert_eq!(enabled.secret_prefix.len(), 12);

    let (st, list_val) = http_call(
        &app,
        "GET",
        "/api/v1/workflows",
        vec![("authorization", format!("Bearer {token_a}"))],
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let page: WorkflowPage<Workflow> = serde_json::from_value(list_val).unwrap();
    assert!(page.items[0].has_webhook);

    // Cross-user isolation: User B cannot enable (409), rotate (404), delete (404), or read User A's config/deliveries!
    let cfg_b: WorkflowWebhookConfig = server.get_workflow_webhook(&actor_b, wf_id).await.unwrap();
    assert!(!cfg_b.enabled);
    assert!(cfg_b.secret_prefix.is_none());
    assert!(matches!(
        server.enable_workflow_webhook(&actor_b, wf_id).await,
        Err(mochiba_state::ServerError::Conflict)
    ));
    assert!(matches!(
        server.rotate_workflow_webhook(&actor_b, wf_id).await,
        Err(mochiba_state::ServerError::NotFound)
    ));
    assert!(matches!(
        server.disable_workflow_webhook(&actor_b, wf_id).await,
        Err(mochiba_state::ServerError::NotFound)
    ));

    // Browser session cookie on /api/v1/webhooks/ is rejected with 403 Forbidden!
    let fake_session_cookie = "a".repeat(64);
    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("cookie", format!("gh_session={fake_session_cookie}")),
            ("authorization", format!("Bearer {}", enabled.secret)),
        ],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Payload > 64 KiB returns 413 Payload Too Large!
    let oversized = vec![b'a'; 65 * 1024];
    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![("authorization", format!("Bearer {}", enabled.secret))],
        oversized,
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // Pre-auth invalid flood (65 bad requests from same attacker peer IP rotating spoofed X-Forwarded-For)
    // STILL gets 429 on attacker peer IP WITHOUT locking out a legitimate authenticated trigger from another peer!
    let attacker_peer: std::net::SocketAddr = "203.0.113.9:40000".parse().unwrap();
    let legit_peer: std::net::SocketAddr = "198.51.100.7:40001".parse().unwrap();
    for i in 0..65 {
        let (st, _) = http_call_with_peer(
            &app,
            "POST",
            &format!("/api/v1/webhooks/workflows/{wf_id}"),
            vec![
                ("x-forwarded-for", format!("198.18.0.{i}, 10.0.0.1")),
                ("authorization", "Bearer wrong-secret".into()),
            ],
            b"{}".to_vec(),
            Some(attacker_peer),
        )
        .await;
        if i < 60 {
            assert_eq!(st, StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
        }
    }

    // Reset workflow-level fail bucket after proving the flood triggered 429 so subsequent
    // auth-revocation assertions in this test observe 401 rather than 429 from the prior flood.
    server
        .webhook_workflow_auth_fail_limits
        .lock()
        .await
        .clear();

    // Legitimate HMAC-SHA256 trigger from clean peer succeeds immediately with template interpolation and delivery dedup!
    let payload = br#"{"repo":{"name":"mochiba"}}"#.to_vec();
    let sig = sign_hmac(&enabled.secret, &payload);
    let (st, val) = http_call_with_peer(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("x-hub-signature-256", sig.clone()),
            ("x-github-event", "push".into()),
            ("x-github-delivery", "deliv-100".into()),
        ],
        payload.clone(),
        Some(legit_peer),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let trig: WorkflowWebhookTriggerResponse = serde_json::from_value(val).unwrap();
    assert!(trig.accepted && !trig.deduplicated);
    let run_id = trig.run_id.unwrap();

    // Verify rendered step & WorkflowTrigger::Webhook stored on run!
    let runs = server.workflow_runs(&actor_a, wf_id, None).await.unwrap();
    assert_eq!(runs.items[0].id, run_id);
    assert_eq!(runs.items[0].steps[0], "Event=push Repo=mochiba");
    assert_eq!(
        runs.items[0].trigger,
        WorkflowTrigger::Webhook {
            delivery_id: Some("deliv-100".into()),
            event: Some("push".into()),
        }
    );

    // User B still sees ZERO deliveries for wf_id!
    let b_delivs = server
        .list_workflow_webhook_deliveries(&actor_b, wf_id, None)
        .await
        .unwrap();
    assert_eq!(b_delivs.items.len(), 0);

    // Duplicate delivery_id returns deduplicated: true with same run_id!
    let (st, dup_val) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("x-forwarded-for", "198.51.100.7".into()),
            ("x-hub-signature-256", sig),
            ("x-github-event", "push".into()),
            ("x-github-delivery", "deliv-100".into()),
        ],
        payload.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let dup: WorkflowWebhookTriggerResponse = serde_json::from_value(dup_val).unwrap();
    assert!(dup.accepted && dup.deduplicated);
    assert_eq!(dup.run_id, Some(run_id));

    // Busy workflow (active_run set) returns 409 Conflict for a new delivery_id!
    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("x-forwarded-for", "198.51.100.7".into()),
            ("x-gitlab-token", enabled.secret.clone()),
            ("x-github-delivery", "deliv-101".into()),
        ],
        payload.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Rotate secret -> old secret returns 401, new secret works!
    let (st, rot_val) = http_call(
        &app,
        "POST",
        &format!("/api/v1/workflows/{wf_id}/webhook/rotate"),
        vec![("authorization", format!("Bearer {token_a}"))],
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rotated: WorkflowWebhookSecretResponse = serde_json::from_value(rot_val).unwrap();
    assert_ne!(rotated.secret, enabled.secret);

    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("x-forwarded-for", "198.51.100.8".into()),
            ("authorization", format!("Bearer {}", enabled.secret)),
        ],
        payload.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Cancel active run and test empty rendered step rejection (400 Bad Request) + post-auth 429!
    mochiba_workflows::WorkflowRuns::cancel_workflow_run(&server, &actor_a, wf_id, run_id)
        .await
        .unwrap();
    let wf_empty_id = RequestId::new();
    server
        .save_workflow(
            &actor_a,
            wf_empty_id,
            SaveWorkflow {
                revision: None,
                definition: WorkflowDefinition {
                    name: "Empty check".into(),
                    source_session: start_a.request.session_id,
                    target: WorkflowTarget::Thread,
                    steps: vec!["{{webhook.json.missing}}".into()],
                    schedule: None,
                },
            },
        )
        .await
        .unwrap();
    let empty_wh = server
        .enable_workflow_webhook(&actor_a, wf_empty_id)
        .await
        .unwrap();
    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_empty_id}"),
        vec![
            ("x-forwarded-for", "198.51.100.8".into()),
            ("authorization", format!("Bearer {}", empty_wh.secret)),
        ],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Trigger post-auth per-workflow quota (10 valid attempts allowed, 11th -> 429).
    for _ in 0..9 {
        let (st, _) = http_call(
            &app,
            "POST",
            &format!("/api/v1/webhooks/workflows/{wf_empty_id}"),
            vec![
                ("x-forwarded-for", "198.51.100.8".into()),
                ("authorization", format!("Bearer {}", empty_wh.secret)),
            ],
            b"{}".to_vec(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }
    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_empty_id}"),
        vec![
            ("x-forwarded-for", "198.51.100.8".into()),
            ("authorization", format!("Bearer {}", empty_wh.secret)),
        ],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

    // Check deliveries list and sweeper!
    let (st, deliv_val) = http_call(
        &app,
        "GET",
        &format!("/api/v1/workflows/{wf_id}/webhook/deliveries"),
        vec![("authorization", format!("Bearer {token_a}"))],
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let deliv_page: WorkflowPage<WorkflowWebhookDelivery> =
        serde_json::from_value(deliv_val).unwrap();
    assert!(deliv_page.items.len() >= 2);
    // Seed expired dedup (>24h old) and >100 delivery receipts to assert sweeper actually deletes them!
    let expired_dedup_key = format!(
        "{}-{wf_id}-expired000000000000000000000000",
        actor_a.actor_id
    );
    server
        .save(
            "workflow_webhook_dedup",
            &expired_dedup_key,
            None,
            &json!({
                "received_at": now().saturating_sub(90_000),
                "run_id": RequestId::new(),
            }),
        )
        .await
        .unwrap();
    for i in 0..105u64 {
        let rid = RequestId::new();
        let dkey = format!("{}-{wf_id}-{rid}", actor_a.actor_id);
        server
            .save(
                "workflow_webhook_deliveries",
                &dkey,
                None,
                &WorkflowWebhookDelivery {
                    id: rid,
                    received_at: now().saturating_sub(1000 - i),
                    event: Some("push".into()),
                    delivery_id: Some(format!("bulk-{i}")),
                    status: "accepted".into(),
                    run_id: None,
                    detail: None,
                },
            )
            .await
            .unwrap();
    }
    server.sweep_workflow_webhooks().await.unwrap();
    assert!(
        server
            .store
            .get("workflow_webhook_dedup", &expired_dedup_key)
            .await
            .unwrap()
            .is_none(),
        "sweeper must delete expired dedup entries"
    );
    let prefix = format!("{}-{wf_id}-", actor_a.actor_id);
    let remaining = server
        .store
        .list_prefix("workflow_webhook_deliveries", &prefix, None, 200)
        .await
        .unwrap();
    assert_eq!(
        remaining.documents.len(),
        100,
        "sweeper must trim delivery history to newest 100 entries"
    );

    // Disable webhook -> revokes immediately and sets has_webhook = false!
    let (st, _) = http_call(
        &app,
        "DELETE",
        &format!("/api/v1/workflows/{wf_id}/webhook"),
        vec![("authorization", format!("Bearer {token_a}"))],
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = http_call(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("x-forwarded-for", "198.51.100.9".into()),
            ("authorization", format!("Bearer {}", rotated.secret)),
        ],
        payload,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let list_after = server.list_workflows(&actor_a, None, false).await.unwrap();
    let wf_after = list_after.items.iter().find(|w| w.id == wf_id).unwrap();
    assert!(!wf_after.has_webhook);

    // Suppress unused helper warning if any.
    let _ = Gatehouse::prune_rate_limits;
}

#[tokio::test]
async fn webhook_distributed_brute_force_trips_per_workflow_fail_cap_without_blocking_valid_secret()
{
    let (_dir, server, actor, start, _) = workflow_fixture().await;
    let wf_id = RequestId::new();
    server
        .save_workflow(
            &actor,
            wf_id,
            SaveWorkflow {
                revision: None,
                definition: WorkflowDefinition {
                    name: "Distributed target".into(),
                    source_session: start.request.session_id,
                    target: WorkflowTarget::Thread,
                    steps: vec!["Run {{webhook.event}}".into()],
                    schedule: None,
                },
            },
        )
        .await
        .unwrap();
    let wh = server.enable_workflow_webhook(&actor, wf_id).await.unwrap();
    let app = mochiba_router::router(server.clone());

    // 65 bad requests from 65 distinct peer IPs still trip per-workflow pre-auth fail cap at #61!
    for i in 0..65u8 {
        let peer: std::net::SocketAddr = format!("198.51.100.{}:41000", i + 1).parse().unwrap();
        let (st, _) = http_call_with_peer(
            &app,
            "POST",
            &format!("/api/v1/webhooks/workflows/{wf_id}"),
            vec![("authorization", "Bearer invalid-token".into())],
            b"{}".to_vec(),
            Some(peer),
        )
        .await;
        if i < 60 {
            assert_eq!(st, StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
        }
    }

    // Legitimate caller with the valid secret from a clean peer IP STILL succeeds!
    let clean_peer: std::net::SocketAddr = "203.0.113.55:42000".parse().unwrap();
    let (st, _) = http_call_with_peer(
        &app,
        "POST",
        &format!("/api/v1/webhooks/workflows/{wf_id}"),
        vec![
            ("authorization", format!("Bearer {}", wh.secret)),
            ("x-mochiba-event", "deploy".into()),
        ],
        b"{}".to_vec(),
        Some(clean_peer),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}
