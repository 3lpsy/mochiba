use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use deployer::{Backend, Bootstrap, DeployError};
use gatehouse_wire::ActorId;
use mochiba_accounts::{ApiTokens as _, UserAccounts as _};
use mochiba_sessions::SessionPolicy as _;
use mochiba_state::{
    Gatehouse, Principal,
    workers::{Registry, Template},
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;
use wire_workers::{WorkerBackend, WorkerTemplate};

const CONFIG: &str = "[orchestrator]\nbackend = \"local\"\n";

struct Driver;
#[async_trait::async_trait]
impl Backend for Driver {
    async fn provision(&self, _: Uuid, _: &Bootstrap) -> Result<(), DeployError> {
        Ok(())
    }
    async fn destroy(&self, _: Uuid) -> Result<(), DeployError> {
        Ok(())
    }
}

async fn send(
    server: &Gatehouse,
    method: &str,
    path: &str,
    token: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let reply = mochiba_router::router(server.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = reply.status();
    let bytes = to_bytes(reply.into_body(), 65536).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn base(id: &str, profile: gatehouse_wire::ProfileId, fingerprint: &str) -> (String, Template) {
    let summary = WorkerTemplate {
        id: id.into(),
        profile_id: profile,
        backend: WorkerBackend::Kubernetes,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 3600,
        runtime_backend: None,
        placement: None,
        description: None,
    };
    let driver = Arc::new(Driver);
    let template = Template {
        summary,
        driver,
        fingerprint: fingerprint.into(),
        config: CONFIG.into(),
    };
    (id.into(), template)
}

struct Setup {
    _directory: tempfile::TempDir,
    server: Gatehouse,
    token: String,
    stranger: String,
    profile: gatehouse_wire::ProfileId,
}

async fn setup() -> Setup {
    let (directory, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [
            base("base", profile.id, "fp-base"),
            base("other", profile.id, "fp-other"),
        ]
        .into(),
    });
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    let request = mochiba_accounts::CreateUser {
        principal: user.clone(),
        username: "stranger".into(),
        password: None,
    };
    server.create_user(&admin, request).await.unwrap();
    let issue = mochiba_accounts::IssueToken {
        principal: user,
        expires_at: mochiba_state::now() + 60,
    };
    let stranger = server.issue_token(&admin, issue).await.unwrap();
    Setup {
        _directory: directory,
        server,
        token,
        stranger,
        profile: profile.id,
    }
}

fn stored(id: &str, base: &str, profile: gatehouse_wire::ProfileId, capacity: u16) -> Value {
    json!({"id": id, "base_template_id": base, "profile_id": profile, "capacity": capacity,
        "lifetime_seconds": 1800, "worker_config": CONFIG})
}

#[tokio::test]
async fn stored_templates_follow_revision_rules_and_file_templates_stay_read_only() {
    let s = setup().await;
    let uri = "/api/v1/worker-templates/small";
    let create = json!({"expected_revision": null, "value": stored("small", "base", s.profile, 1)});
    for (method, path) in [
        ("GET", uri),
        ("PUT", uri),
        (
            "DELETE",
            "/api/v1/worker-templates/small?expected_revision=1",
        ),
    ] {
        assert_eq!(
            send(&s.server, method, path, &s.stranger, &create).await.0,
            StatusCode::FORBIDDEN
        );
    }

    let (status, body) = send(&s.server, "PUT", uri, &s.token, &create).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let revision = body["revision"].as_u64().unwrap();
    assert_eq!(body["source"], "stored");
    assert_eq!(body["summary"]["backend"], "kubernetes");
    assert_eq!(body["value"], stored("small", "base", s.profile, 1));
    assert_eq!(
        send(&s.server, "PUT", uri, &s.token, &create).await.0,
        StatusCode::CONFLICT
    );

    let stale =
        json!({"expected_revision": revision + 1, "value": stored("small", "base", s.profile, 2)});
    assert_eq!(
        send(&s.server, "PUT", uri, &s.token, &stale).await.0,
        StatusCode::CONFLICT
    );
    let moved =
        json!({"expected_revision": revision, "value": stored("small", "other", s.profile, 1)});
    assert_eq!(
        send(&s.server, "PUT", uri, &s.token, &moved).await.0,
        StatusCode::CONFLICT
    );
    let update =
        json!({"expected_revision": revision, "value": stored("small", "base", s.profile, 2)});
    let (status, body) = send(&s.server, "PUT", uri, &s.token, &update).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["revision"].as_u64().unwrap() > revision);
    assert_eq!(
        send(&s.server, "GET", uri, &s.token, &Value::Null).await.1,
        body
    );

    let (status, body) = send(
        &s.server,
        "GET",
        "/api/v1/worker-templates/base",
        &s.token,
        &Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (body["revision"].clone(), body["read_only"].clone()),
        (Value::Null, json!(true))
    );
    let shadow = json!({"expected_revision": null, "value": stored("base", "other", s.profile, 1)});
    assert_eq!(
        send(
            &s.server,
            "PUT",
            "/api/v1/worker-templates/base",
            &s.token,
            &shadow
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let path = "/api/v1/worker-templates/base?expected_revision=1";
    assert_eq!(
        send(&s.server, "DELETE", path, &s.token, &Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    let (_, list) = send(
        &s.server,
        "GET",
        "/api/v1/worker-templates",
        &s.stranger,
        &Value::Null,
    )
    .await;
    let small = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "small")
        .unwrap();
    assert_eq!(
        (small["source"].clone(), small["read_only"].clone()),
        (json!("stored"), json!(false))
    );
}

#[tokio::test]
async fn a_stored_template_is_validated_like_a_file_template() {
    let s = setup().await;
    let uri = "/api/v1/worker-templates/bad";
    let mut value = stored("bad", "base", s.profile, 1);
    for (key, invalid) in [
        ("lifetime_seconds", json!(7200)),
        ("base_template_id", json!("missing")),
        ("capacity", json!(0)),
        (
            "worker_config",
            json!(format!(
                "{CONFIG}\n[network]\nenabled = true\negress_credential_injection = true\n"
            )),
        ),
    ] {
        let original = value[key].clone();
        value[key] = invalid;
        let body = json!({"expected_revision": null, "value": value});
        assert_eq!(
            send(&s.server, "PUT", uri, &s.token, &body).await.0,
            StatusCode::BAD_REQUEST,
            "{key}"
        );
        value[key] = original;
    }
}

#[tokio::test]
async fn a_leased_stored_template_cannot_be_deleted() {
    let s = setup().await;
    for id in ["small", "spare"] {
        let body = json!({"expected_revision": null, "value": stored(id, "base", s.profile, 1)});
        assert_eq!(
            send(
                &s.server,
                "PUT",
                &format!("/api/v1/worker-templates/{id}"),
                &s.token,
                &body
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    let lease = format!("/api/v1/worker-leases/{}", Uuid::now_v7());
    let (status, body) = send(
        &s.server,
        "PUT",
        &lease,
        &s.token,
        &json!({"template_id": "small"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["template_id"], "small");

    let (_, small) = send(
        &s.server,
        "GET",
        "/api/v1/worker-templates/small",
        &s.token,
        &Value::Null,
    )
    .await;
    let revision = small["revision"].as_u64().unwrap();
    let path = format!("/api/v1/worker-templates/small?expected_revision={revision}");
    assert_eq!(
        send(&s.server, "DELETE", &path, &s.token, &Value::Null)
            .await
            .0,
        StatusCode::CONFLICT
    );

    let (_, spare) = send(
        &s.server,
        "GET",
        "/api/v1/worker-templates/spare",
        &s.token,
        &Value::Null,
    )
    .await;
    let revision = spare["revision"].as_u64().unwrap();
    let wrong = format!(
        "/api/v1/worker-templates/spare?expected_revision={}",
        revision + 1
    );
    assert_eq!(
        send(&s.server, "DELETE", &wrong, &s.token, &Value::Null)
            .await
            .0,
        StatusCode::CONFLICT
    );
    let path = format!("/api/v1/worker-templates/spare?expected_revision={revision}");
    assert_eq!(
        send(&s.server, "DELETE", &path, &s.token, &Value::Null)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(
            &s.server,
            "GET",
            "/api/v1/worker-templates/spare",
            &s.token,
            &Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&s.server, "DELETE", &path, &s.token, &Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_template_whose_base_left_or_shrank_stays_readable_and_deletable() {
    let mut s = setup().await;
    for (id, base) in [("orphan", "other"), ("outgrown", "base")] {
        let create = json!({"expected_revision": null, "value": stored(id, base, s.profile, 1)});
        let uri = format!("/api/v1/worker-templates/{id}");
        assert_eq!(
            send(&s.server, "PUT", &uri, &s.token, &create).await.0,
            StatusCode::OK
        );
    }
    // The operator drops "other" and shortens "base" below the stored lifetime.
    let (id, mut shorter) = base("base", s.profile, "fp-base");
    shorter.summary.lifetime_seconds = 600;
    s.server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [(id, shorter)].into(),
    });
    for (id, is_base_available) in [("orphan", false), ("outgrown", true)] {
        let uri = format!("/api/v1/worker-templates/{id}");
        let (status, body) = send(&s.server, "GET", &uri, &s.token, &Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{id}: {body}");
        assert_eq!(body["is_base_available"], is_base_available, "{id}");
        assert!(body["summary"].is_null(), "{id}");
        assert_eq!(
            body["value"],
            stored(
                id,
                if is_base_available { "base" } else { "other" },
                s.profile,
                1
            )
        );
        let delete = format!("{uri}?expected_revision={}", body["revision"]);
        let status = send(&s.server, "DELETE", &delete, &s.token, &Value::Null)
            .await
            .0;
        assert_eq!(status, StatusCode::NO_CONTENT, "{id}");
    }
}
