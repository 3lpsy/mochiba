use crate::{
    ExternalDeployConfig,
    backend::{MAX_LIST_ITEMS, MAX_LIST_PAGES},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use deployer::{Backend, Bootstrap, DeployError};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as AutoHttpBuilder,
    service::TowerToHyperService,
};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    server::WebPkiClientVerifier,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tempfile::TempDir;
use tokio::{net::TcpListener, sync::Mutex};
use tokio_rustls::TlsAcceptor;
use url::Url;
use uuid::Uuid;

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gateway.example:8443".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTESTCA\n-----END CERTIFICATE-----\n".to_owned(),
        token: "single-use-enrollment-token".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    }
}

fn base_config(endpoint: &str, dir: &TempDir) -> ExternalDeployConfig {
    let ca_file = dir.path().join("ca.pem");
    let token_file = dir.path().join("token");
    if !ca_file.exists() {
        fs::write(&ca_file, "placeholder-ca").unwrap();
    }
    if !token_file.exists() {
        fs::write(&token_file, "bridge-secret-token\n").unwrap();
    }
    ExternalDeployConfig {
        endpoint: Url::parse(endpoint).unwrap(),
        ca_file,
        token_file,
        client_cert_file: None,
        client_key_file: None,
        timeout_secs: 60,
        display_provider: Some("proxmox".to_owned()),
        provider_config: Some(json!({"node": "pve1", "pool": "workers"})),
        allow_test_loopback_http: false,
    }
}

fn loopback_config(endpoint: &str, dir: &TempDir) -> ExternalDeployConfig {
    let mut cfg = base_config(endpoint, dir);
    cfg.allow_test_loopback_http = true;
    cfg
}

async fn spawn_http_server(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

fn generate_ca() -> CertifiedIssuer<'static, KeyPair> {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
}

fn generate_leaf(
    ca: &CertifiedIssuer<'_, KeyPair>,
    sans: Vec<String>,
    eku: ExtendedKeyUsagePurpose,
) -> (CertificateDer<'static>, String, KeyPair) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(sans).unwrap();
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![eku];
    let cert = params.signed_by(&key, ca).unwrap();
    (cert.der().clone(), cert.pem(), key)
}

async fn spawn_https_server(
    app: Router,
    server_ca: &CertifiedIssuer<'_, KeyPair>,
    client_ca: Option<&CertifiedIssuer<'_, KeyPair>>,
) -> String {
    let (server_der, _, server_key) = generate_leaf(
        server_ca,
        vec!["127.0.0.1".to_owned()],
        ExtendedKeyUsagePurpose::ServerAuth,
    );
    let chain = vec![server_der, server_ca.der().clone()];
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap();
    let mut tls_cfg = if let Some(cca) = client_ca {
        let mut roots = RootCertStore::empty();
        roots.add(cca.der().clone()).unwrap();
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .unwrap();
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                chain,
                PrivatePkcs8KeyDer::from(server_key.serialize_der()).into(),
            )
            .unwrap()
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(
                chain,
                PrivatePkcs8KeyDer::from(server_key.serialize_der()).into(),
            )
            .unwrap()
    };
    tls_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            let app = app.clone();
            tokio::spawn(async move {
                let Ok(stream) = acceptor.accept(socket).await else {
                    return;
                };
                let io = TokioIo::new(stream);
                let service = TowerToHyperService::new(app);
                let _ = AutoHttpBuilder::new(TokioExecutor::new())
                    .serve_connection(io, service)
                    .await;
            });
        }
    });
    format!("https://{addr}")
}

#[test]
fn config_validation_enforces_endpoint_and_tls_path_bounds() {
    let dir = TempDir::new().unwrap();
    let valid = base_config("https://bridge.example:8443/prefix", &dir);
    valid.validate().unwrap();
    assert_eq!(
        valid.normalized_display_provider().as_deref(),
        Some("proxmox")
    );

    // Debug output must not dump provider_config contents.
    let debug = format!("{valid:?}");
    assert!(!debug.contains("pve1"));
    assert!(debug.contains("<redacted>"));

    // Non-HTTPS, credentials, query, fragment, double-slash, traversal, and oversized URLs fail.
    for bad_url in [
        "http://127.0.0.1:8080".to_owned(),
        "http://bridge.example".to_owned(),
        "https://user:pass@bridge.example".to_owned(),
        "https://user@bridge.example".to_owned(),
        "https://bridge.example/api?foo=bar".to_owned(),
        "https://bridge.example/api#frag".to_owned(),
        "https://bridge.example/api//workers".to_owned(),
        "https://bridge.example/api/foo..bar".to_owned(),
        format!("https://bridge.example/{}", "a".repeat(2_040)),
    ] {
        let mut cfg = valid.clone();
        cfg.endpoint = Url::parse(&bad_url).unwrap();
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "{bad_url}"
        );
    }

    // Raw JSON traversal and encoded dot-segments are rejected before URL normalization.
    for raw_bad_url in [
        "https://bridge.example/api/../secret",
        "https://bridge.example/api/./v1",
        "https://bridge.example/api/.",
        "https://bridge.example/api/%2e%2e/secret",
        "https://bridge.example/api/%2fsecret",
        "https://bridge.example/api//workers",
    ] {
        assert!(
            serde_json::from_value::<ExternalDeployConfig>(json!({
                "endpoint": raw_bad_url,
                "ca_file": "/etc/gatehouse/ca.pem",
                "token_file": "/run/secrets/bridge-token"
            }))
            .is_err(),
            "{raw_bad_url}"
        );
    }

    // Relative, root-only, traversal, and control-char file paths fail.
    for bad_path in [
        PathBuf::from("relative/ca.pem"),
        PathBuf::from("/"),
        PathBuf::from("/etc/../ca.pem"),
        PathBuf::from("/etc/ca\npem"),
    ] {
        let mut cfg = valid.clone();
        cfg.ca_file = bad_path.clone();
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
        let mut cfg = valid.clone();
        cfg.token_file = bad_path;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    // Half-configured mTLS cert/key pairs fail; paired absolute paths succeed.
    let mut half_cert = valid.clone();
    half_cert.client_cert_file = Some(dir.path().join("client.pem"));
    assert!(matches!(half_cert.validate(), Err(DeployError::Invalid)));

    let mut half_key = valid.clone();
    half_key.client_key_file = Some(dir.path().join("client.key"));
    assert!(matches!(half_key.validate(), Err(DeployError::Invalid)));

    let mut paired = valid;
    paired.client_cert_file = Some(dir.path().join("client.pem"));
    paired.client_key_file = Some(dir.path().join("client.key"));
    paired.validate().unwrap();
}

#[test]
fn config_validation_enforces_defaults_timeout_label_and_provider_config_limits() {
    let dir = TempDir::new().unwrap();
    let valid = base_config("https://bridge.example:8443/prefix", &dir);

    // Deserialization sets default timeout_secs = 60 and rejects unknown fields.
    let parsed: ExternalDeployConfig = serde_json::from_value(json!({
        "endpoint": "https://bridge.example/api",
        "ca_file": "/etc/gatehouse/ca.pem",
        "token_file": "/run/secrets/bridge-token",
        "display_provider": "  Proxmox VE  "
    }))
    .unwrap();
    assert_eq!(parsed.timeout_secs, 60);
    parsed.validate().unwrap();
    assert_eq!(
        parsed.normalized_display_provider().as_deref(),
        Some("Proxmox VE")
    );
    assert!(
        serde_json::from_value::<ExternalDeployConfig>(json!({
            "endpoint": "https://bridge.example",
            "ca_file": "/etc/gatehouse/ca.pem",
            "token_file": "/run/secrets/bridge-token",
            "unexpected": true
        }))
        .is_err()
    );

    // Timeout bounds: 5..=300.
    for bad_timeout in [0, 4, 301] {
        let mut cfg = valid.clone();
        cfg.timeout_secs = bad_timeout;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
    for ok_timeout in [5, 300] {
        let mut cfg = valid.clone();
        cfg.timeout_secs = ok_timeout;
        cfg.validate().unwrap();
    }

    // display_provider bounds and character rules.
    for bad_label in [
        String::new(),
        "   ".to_owned(),
        "a".repeat(33),
        "-leading".to_owned(),
        "trailing-".to_owned(),
        "double  space".to_owned(),
        "bad/slash".to_owned(),
        "ctrl\nchar".to_owned(),
    ] {
        let mut cfg = valid.clone();
        cfg.display_provider = Some(bad_label.clone());
        assert!(
            matches!(cfg.validate(), Err(DeployError::Invalid)),
            "{bad_label:?}"
        );
    }

    // provider_config size (>16 KiB) and depth (>16) limits.
    let mut oversized = valid.clone();
    oversized.provider_config = Some(json!({"blob": "x".repeat(16_400)}));
    assert!(matches!(oversized.validate(), Err(DeployError::Invalid)));

    let mut nested = json!("leaf");
    for _ in 0..17 {
        nested = json!({"k": nested});
    }
    let mut too_deep = valid;
    too_deep.provider_config = Some(nested);
    assert!(matches!(too_deep.validate(), Err(DeployError::Invalid)));
}

#[tokio::test]
async fn provision_sends_expected_contract_handles_statuses_and_enforces_zero_secret() {
    #[derive(Default)]
    struct Capture {
        status: Mutex<StatusCode>,
        requests: Mutex<Vec<(String, String, Value)>>,
    }

    let state = Arc::new(Capture {
        status: Mutex::new(StatusCode::CREATED),
        requests: Mutex::new(Vec::new()),
    });

    let app =
        Router::new()
            .route(
                "/bridge/api/v1/workers",
                post(
                    |State(cap): State<Arc<Capture>>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        let auth = headers
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_owned();
                        let idem = headers
                            .get("idempotency-key")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_owned();
                        cap.requests.lock().await.push((auth, idem, body));
                        *cap.status.lock().await
                    },
                ),
            )
            .with_state(state.clone());

    let origin = spawn_http_server(app).await;
    let dir = TempDir::new().unwrap();
    let cfg = loopback_config(&format!("{origin}/bridge/api"), &dir);
    let lease_id = Uuid::now_v7();
    let bootstrap = sample_bootstrap();

    // 200, 201, 202 succeed; verify exact headers and JSON body.
    for code in [StatusCode::OK, StatusCode::CREATED, StatusCode::ACCEPTED] {
        *state.status.lock().await = code;
        cfg.provision(lease_id, &bootstrap).await.unwrap();
    }
    {
        let reqs = state.requests.lock().await;
        assert_eq!(reqs.len(), 3);
        let (auth, idem, body) = &reqs[0];
        assert_eq!(auth, "Bearer bridge-secret-token");
        assert_eq!(idem, &lease_id.to_string());
        assert_eq!(body["lease_id"], lease_id.to_string());
        assert_eq!(body["machine_name"], format!("mochiba-{lease_id}"));
        assert_eq!(body["bootstrap"]["endpoint"], bootstrap.endpoint);
        assert_eq!(body["bootstrap"]["server_ca"], bootstrap.server_ca);
        assert_eq!(body["bootstrap"]["token"], bootstrap.token);
        assert_eq!(
            body["bootstrap"]["orchestrator_config"],
            bootstrap.orchestrator_config
        );
        assert_eq!(
            body["provider_config"],
            json!({"node": "pve1", "pool": "workers"})
        );
    }

    // Omitted provider_config is omitted from serialized JSON.
    let mut no_provider_cfg = cfg.clone();
    no_provider_cfg.provider_config = None;
    *state.status.lock().await = StatusCode::CREATED;
    no_provider_cfg
        .provision(lease_id, &bootstrap)
        .await
        .unwrap();
    {
        let reqs = state.requests.lock().await;
        let last_body = &reqs.last().unwrap().2;
        assert!(last_body.get("provider_config").is_none());
    }

    // 409 -> Conflict; 401/500/503 -> Unavailable.
    *state.status.lock().await = StatusCode::CONFLICT;
    assert!(matches!(
        cfg.provision(lease_id, &bootstrap).await,
        Err(DeployError::Conflict)
    ));
    for code in [
        StatusCode::UNAUTHORIZED,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        *state.status.lock().await = code;
        assert!(matches!(
            cfg.provision(lease_id, &bootstrap).await,
            Err(DeployError::Unavailable)
        ));
    }

    // Zero-secret violation is rejected before any HTTP call is sent.
    let count_before = state.requests.lock().await.len();
    let mut bad_bootstrap = sample_bootstrap();
    bad_bootstrap.orchestrator_config = "BEGIN OPENSSH PRIVATE KEY".to_owned();
    assert!(matches!(
        cfg.provision(lease_id, &bad_bootstrap).await,
        Err(DeployError::Invalid)
    ));
    assert_eq!(state.requests.lock().await.len(), count_before);
}

#[tokio::test]
async fn provision_and_destroy_reject_nil_uuid_bad_bootstrap_endpoint_and_non_utf8_token() {
    let hits = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route(
            "/v1/workers",
            post(|State(count): State<Arc<AtomicUsize>>| async move {
                count.fetch_add(1, Ordering::SeqCst);
                StatusCode::CREATED
            }),
        )
        .route(
            "/v1/workers/{id}",
            delete(|State(count): State<Arc<AtomicUsize>>| async move {
                count.fetch_add(1, Ordering::SeqCst);
                StatusCode::NO_CONTENT
            }),
        )
        .with_state(hits.clone());

    let origin = spawn_http_server(app).await;
    let dir = TempDir::new().unwrap();
    let cfg = loopback_config(&origin, &dir);
    let bootstrap = sample_bootstrap();

    assert!(matches!(
        cfg.provision(Uuid::nil(), &bootstrap).await,
        Err(DeployError::Invalid)
    ));
    assert!(matches!(
        cfg.destroy(Uuid::nil()).await,
        Err(DeployError::Invalid)
    ));

    let lease_id = Uuid::now_v7();
    for bad_endpoint in [
        "",
        "http://gateway.example:8443",
        "https://gateway.example/has space",
        "https://gateway.example\n",
        "https://user@gateway.example",
        "https://gateway.example?x=1",
    ] {
        let mut bad = sample_bootstrap();
        bad.endpoint = bad_endpoint.to_owned();
        assert!(
            matches!(
                cfg.provision(lease_id, &bad).await,
                Err(DeployError::Invalid)
            ),
            "{bad_endpoint:?}"
        );
    }

    fs::write(&cfg.token_file, [0xff, 0xfe, b'\n']).unwrap();
    assert!(matches!(
        cfg.provision(lease_id, &bootstrap).await,
        Err(DeployError::Invalid)
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn destroy_maps_status_codes_and_retains_slot_on_202() {
    struct DestroyState {
        status: Mutex<StatusCode>,
        seen_ids: Mutex<Vec<String>>,
    }

    let state = Arc::new(DestroyState {
        status: Mutex::new(StatusCode::NO_CONTENT),
        seen_ids: Mutex::new(Vec::new()),
    });

    let app = Router::new()
        .route(
            "/v1/workers/{id}",
            delete(
                |State(st): State<Arc<DestroyState>>, AxumPath(id): AxumPath<String>| async move {
                    st.seen_ids.lock().await.push(id);
                    *st.status.lock().await
                },
            ),
        )
        .with_state(state.clone());

    let origin = spawn_http_server(app).await;
    let dir = TempDir::new().unwrap();
    let cfg = loopback_config(&origin, &dir);
    let lease_id = Uuid::now_v7();

    for ok_code in [
        StatusCode::OK,
        StatusCode::NO_CONTENT,
        StatusCode::NOT_FOUND,
    ] {
        *state.status.lock().await = ok_code;
        cfg.destroy(lease_id).await.unwrap();
    }
    assert_eq!(
        *state.seen_ids.lock().await,
        vec![
            lease_id.to_string(),
            lease_id.to_string(),
            lease_id.to_string()
        ]
    );

    *state.status.lock().await = StatusCode::ACCEPTED;
    assert!(matches!(
        cfg.destroy(lease_id).await,
        Err(DeployError::Unavailable)
    ));

    *state.status.lock().await = StatusCode::CONFLICT;
    assert!(matches!(
        cfg.destroy(lease_id).await,
        Err(DeployError::Conflict)
    ));

    *state.status.lock().await = StatusCode::INTERNAL_SERVER_ERROR;
    assert!(matches!(
        cfg.destroy(lease_id).await,
        Err(DeployError::Unavailable)
    ));
}

#[tokio::test]
async fn list_managed_paginates_deduplicates_and_guards_loops_limits_and_uuids() {
    let id1 = Uuid::now_v7();
    let id2 = Uuid::now_v7();
    let id3 = Uuid::now_v7();
    let special_cursor = "page+2/next&k=v".to_owned();

    let mut pages = BTreeMap::new();
    pages.insert(
        String::new(),
        json!({
            "items": [{"lease_id": id1.to_string()}, {"lease_id": id2.to_string()}],
            "next": special_cursor
        }),
    );
    pages.insert(
        special_cursor.clone(),
        json!({
            "items": [{"lease_id": id2.to_string()}, {"lease_id": id3.to_string()}],
            "next": null
        }),
    );
    let pages = Arc::new(pages);

    let app = Router::new()
        .route(
            "/sub/v1/workers",
            get(
                |State(map): State<Arc<BTreeMap<String, Value>>>,
                 Query(params): Query<BTreeMap<String, String>>| async move {
                    let key = params.get("cursor").cloned().unwrap_or_default();
                    match map.get(&key) {
                        Some(body) => (StatusCode::OK, Json(body.clone())).into_response(),
                        None => StatusCode::BAD_REQUEST.into_response(),
                    }
                },
            ),
        )
        .with_state(pages);

    let origin = spawn_http_server(app).await;
    let dir = TempDir::new().unwrap();
    let cfg = loopback_config(&format!("{origin}/sub/"), &dir);
    let mut got = cfg.list_managed().await.unwrap();
    let mut expected = vec![id1, id2, id3];
    got.sort();
    expected.sort();
    assert_eq!(got, expected);

    // Cursor loop A -> B -> A fails closed.
    let loop_app = Router::new().route(
        "/v1/workers",
        get(
            |Query(params): Query<BTreeMap<String, String>>| async move {
                let next = match params.get("cursor").map(String::as_str) {
                    Some("cursor-a") => "cursor-b",
                    _ => "cursor-a",
                };
                Json(json!({"items": [], "next": next}))
            },
        ),
    );
    let loop_cfg = loopback_config(&spawn_http_server(loop_app).await, &dir);
    assert!(matches!(
        loop_cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    // Page overflow past MAX_LIST_PAGES fails closed.
    let counter = Arc::new(AtomicUsize::new(0));
    let overflow_app = Router::new()
        .route(
            "/v1/workers",
            get(|State(count): State<Arc<AtomicUsize>>| async move {
                let idx = count.fetch_add(1, Ordering::SeqCst);
                Json(json!({"items": [], "next": format!("p-{idx}")}))
            }),
        )
        .with_state(counter.clone());
    let overflow_cfg = loopback_config(&spawn_http_server(overflow_app).await, &dir);
    assert!(matches!(
        overflow_cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(counter.load(Ordering::SeqCst), MAX_LIST_PAGES);

    // Invalid cursors (empty, >1024 bytes, control char) and invalid UUIDs fail closed.
    for bad_body in [
        json!({"items": [], "next": ""}),
        json!({"items": [], "next": "c".repeat(1_025)}),
        json!({"items": [], "next": "bad\ncursor"}),
        json!({"items": [{"lease_id": "not-a-uuid"}]}),
        json!({"items": [{"lease_id": id1.to_string().to_uppercase()}]}),
        json!({"items": [{"lease_id": Uuid::nil().to_string()}]}),
    ] {
        let body = Arc::new(bad_body);
        let bad_app = Router::new()
            .route(
                "/v1/workers",
                get(|State(b): State<Arc<Value>>| async move { Json((*b).clone()) }),
            )
            .with_state(body);
        let bad_cfg = loopback_config(&spawn_http_server(bad_app).await, &dir);
        assert!(matches!(
            bad_cfg.list_managed().await,
            Err(DeployError::Unavailable)
        ));
    }
}

#[tokio::test]
async fn list_managed_enforces_total_item_cap_and_aggregate_deadline() {
    let dir = TempDir::new().unwrap();

    // 1. Total item cap across pages fails closed once MAX_LIST_ITEMS is exceeded.
    let page_size = 2_001usize;
    let items: Vec<Value> = (0..page_size)
        .map(|_| json!({"lease_id": Uuid::now_v7().to_string()}))
        .collect();
    let page_items = Arc::new(items);
    let page_counter = Arc::new(AtomicUsize::new(0));
    let cap_app = Router::new()
        .route(
            "/v1/workers",
            get(
                move |State((items, count)): State<(Arc<Vec<Value>>, Arc<AtomicUsize>)>| async move {
                    let idx = count.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"items": *items, "next": format!("p-{idx}")}))
                },
            ),
        )
        .with_state((page_items, page_counter.clone()));
    let cap_cfg = loopback_config(&spawn_http_server(cap_app).await, &dir);
    assert!(matches!(
        cap_cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));
    let expected_pages = (MAX_LIST_ITEMS / page_size) + 1;
    assert_eq!(page_counter.load(Ordering::SeqCst), expected_pages);

    // 2. Aggregate wall-clock deadline aborts slow multi-page pagination.
    let slow_counter = Arc::new(AtomicUsize::new(0));
    let slow_app = Router::new()
        .route(
            "/v1/workers",
            get(|State(count): State<Arc<AtomicUsize>>| async move {
                let idx = count.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(35)).await;
                Json(json!({"items": [], "next": format!("slow-{idx}")}))
            }),
        )
        .with_state(slow_counter.clone());
    let slow_cfg = loopback_config(&spawn_http_server(slow_app).await, &dir);
    assert!(matches!(
        slow_cfg
            .list_managed_with_deadline(std::time::Duration::from_millis(90))
            .await,
        Err(DeployError::Unavailable)
    ));
    assert!(slow_counter.load(Ordering::SeqCst) < MAX_LIST_PAGES);
}

#[tokio::test]
async fn token_rotation_response_bounds_and_redirect_refusal() {
    let dir = TempDir::new().unwrap();

    // 1. Request-time token_file rotation.
    let seen_tokens = Arc::new(Mutex::new(Vec::<String>::new()));
    let rot_app = Router::new()
        .route(
            "/v1/workers",
            get(
                |State(seen): State<Arc<Mutex<Vec<String>>>>, headers: HeaderMap| async move {
                    if let Some(auth) = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                    {
                        seen.lock().await.push(auth.to_owned());
                    }
                    Json(json!({"items": []}))
                },
            ),
        )
        .with_state(seen_tokens.clone());
    let rot_cfg = loopback_config(&spawn_http_server(rot_app).await, &dir);
    fs::write(&rot_cfg.token_file, "token-v1\n").unwrap();
    rot_cfg.list_managed().await.unwrap();
    fs::write(&rot_cfg.token_file, "token-v2\n").unwrap();
    rot_cfg.list_managed().await.unwrap();
    assert_eq!(
        *seen_tokens.lock().await,
        vec!["Bearer token-v1", "Bearer token-v2"]
    );

    // 2. Oversized responses (> 1 MiB) rejected for both Content-Length and chunked bodies.
    let oversized_len_app = Router::new().route(
        "/v1/workers",
        get(|| async {
            let big = "a".repeat(1_048_600);
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_LENGTH, big.len())
                .body(Body::from(big))
                .unwrap()
        }),
    );
    let oversized_len_cfg = loopback_config(&spawn_http_server(oversized_len_app).await, &dir);
    assert!(matches!(
        oversized_len_cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    let oversized_chunked_app = Router::new().route(
        "/v1/workers",
        get(|| async {
            Response::builder()
                .status(StatusCode::OK)
                .body(Body::new(ChunkStream {
                    remaining: 1_048_600,
                }))
                .unwrap()
        }),
    );
    let oversized_chunked_cfg =
        loopback_config(&spawn_http_server(oversized_chunked_app).await, &dir);
    assert!(matches!(
        oversized_chunked_cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    // 3. Redirect refusal: target receives zero hits on 302 and 307.
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_app = Router::new()
        .route(
            "/v1/workers",
            get(|State(hits): State<Arc<AtomicUsize>>| async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Json(json!({"items": []}))
            }),
        )
        .with_state(target_hits.clone());
    let target_origin = spawn_http_server(target_app).await;

    for redirect_code in [StatusCode::FOUND, StatusCode::TEMPORARY_REDIRECT] {
        let location = format!("{target_origin}/v1/workers");
        let redir_app = Router::new().route(
            "/v1/workers",
            get(move || {
                let loc = location.clone();
                async move {
                    Response::builder()
                        .status(redirect_code)
                        .header(header::LOCATION, loc)
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        );
        let redir_cfg = loopback_config(&spawn_http_server(redir_app).await, &dir);
        assert!(matches!(
            redir_cfg.list_managed().await,
            Err(DeployError::Unavailable)
        ));
    }
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
}

struct ChunkStream {
    remaining: usize,
}

impl axum::body::HttpBody for ChunkStream {
    type Data = axum::body::Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        if self.remaining == 0 {
            return std::task::Poll::Ready(None);
        }
        let step = self.remaining.min(65_536);
        self.remaining -= step;
        std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(axum::body::Bytes::from(
            vec![b'x'; step],
        )))))
    }
}

#[tokio::test]
async fn https_pinned_ca_and_mtls_enforcement() {
    let dir = TempDir::new().unwrap();
    let server_ca = generate_ca();
    let untrusted_ca = generate_ca();
    let client_ca = generate_ca();
    let (_, client_cert_pem, client_key) = generate_leaf(
        &client_ca,
        vec!["gatehouse-client".to_owned()],
        ExtendedKeyUsagePurpose::ClientAuth,
    );

    let ca_file = dir.path().join("server-ca.pem");
    let wrong_ca_file = dir.path().join("wrong-ca.pem");
    let client_cert_file = dir.path().join("client-cert.pem");
    let client_key_file = dir.path().join("client-key.pem");
    let token_file = dir.path().join("token");
    fs::write(&ca_file, server_ca.pem()).unwrap();
    fs::write(&wrong_ca_file, untrusted_ca.pem()).unwrap();
    fs::write(&client_cert_file, &client_cert_pem).unwrap();
    fs::write(&client_key_file, client_key.serialize_pem()).unwrap();
    fs::write(&token_file, "tls-token\n").unwrap();

    let lease_id = Uuid::now_v7();
    let make_app = move || {
        Router::new().route(
            "/v1/workers",
            get(
                move || async move { Json(json!({"items": [{"lease_id": lease_id.to_string()}]})) },
            ),
        )
    };

    // 1. Server-only HTTPS with pinned CA.
    let tls_origin = spawn_https_server(make_app(), &server_ca, None).await;
    let mut cfg = ExternalDeployConfig {
        endpoint: Url::parse(&tls_origin).unwrap(),
        ca_file: ca_file.clone(),
        token_file: token_file.clone(),
        client_cert_file: None,
        client_key_file: None,
        timeout_secs: 30,
        display_provider: None,
        provider_config: None,
        allow_test_loopback_http: false,
    };
    assert_eq!(cfg.list_managed().await.unwrap(), vec![lease_id]);

    // Untrusted CA fails closed.
    cfg.ca_file = wrong_ca_file;
    assert!(matches!(
        cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    // 2. mTLS-enforcing HTTPS server.
    let mtls_origin = spawn_https_server(make_app(), &server_ca, Some(&client_ca)).await;
    let mut mtls_cfg = ExternalDeployConfig {
        endpoint: Url::parse(&mtls_origin).unwrap(),
        ca_file,
        token_file,
        client_cert_file: None,
        client_key_file: None,
        timeout_secs: 30,
        display_provider: Some("gcp".to_owned()),
        provider_config: None,
        allow_test_loopback_http: false,
    };
    // Without client cert -> fails closed.
    assert!(matches!(
        mtls_cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    // With valid client cert + key -> succeeds.
    mtls_cfg.client_cert_file = Some(client_cert_file);
    mtls_cfg.client_key_file = Some(client_key_file);
    assert_eq!(mtls_cfg.list_managed().await.unwrap(), vec![lease_id]);
}
