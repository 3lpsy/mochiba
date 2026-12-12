use crate::{
    BoatDeployConfig, bootstrap,
    client::BoatClient,
    wire::{LABEL_COMPUTE_ID, LABEL_MANAGED_BY, RunCommandRequest},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use deployer::{Backend, Bootstrap, DeployError};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Debug)]
struct RecordedCommand {
    sandbox_id: String,
    command: String,
    detached: bool,
}

#[derive(Clone, Debug)]
struct SandboxRecord {
    id: String,
    name: String,
    status: String,
    labels: BTreeMap<String, String>,
    poll_statuses: VecDeque<String>,
    stay_alive_after_delete: bool,
}

#[derive(Default)]
struct MockState {
    expected_token: String,
    expected_org: Option<String>,
    sandboxes: Vec<SandboxRecord>,
    create_status: String,
    create_conflict: bool,
    create_response_override: Option<Value>,
    last_create_body: Option<Value>,
    last_idempotency_key: Option<String>,
    get_count: usize,
    stall_get: Option<Duration>,
    stall_stop: Option<Duration>,
    enroll_response: Option<(StatusCode, Value)>,
    daemon_response: Option<(StatusCode, Value)>,
    stop_status: Option<StatusCode>,
    delete_status: Option<StatusCode>,
    stop_calls: Vec<String>,
    delete_calls: Vec<String>,
    commands: Vec<RecordedCommand>,
    redirect_to: Option<String>,
    redirect_target_hits: usize,
    paged_responses: Option<Vec<(Option<String>, Value)>>,
    recorded_cursors: Vec<Option<String>>,
    recorded_raw_queries: Vec<Option<String>>,
}

impl MockState {
    fn new(token: &str) -> Self {
        Self {
            expected_token: token.to_owned(),
            create_status: "running".to_owned(),
            ..Self::default()
        }
    }
}

type SharedMock = Arc<Mutex<MockState>>;

fn write_private_file(dir: &TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, content).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    path
}

fn generate_ca_and_leaf(
    cn: &str,
) -> (
    String,
    rustls::pki_types::CertificateDer<'static>,
    rustls::pki_types::PrivateKeyDer<'static>,
) {
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.distinguished_name = rcgen::DistinguishedName::new();
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, cn);
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();

    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let leaf = leaf_params.signed_by(&leaf_key, &ca).unwrap();

    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into());
    (ca.pem(), leaf.der().clone(), key_der)
}

async fn spawn_https_mock(state: SharedMock) -> (SocketAddr, String, JoinHandle<()>) {
    let (ca_pem, leaf_der, key_der) = generate_ca_and_leaf("boat-test-ca");
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf_der], key_der)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let app = Router::new().fallback(mock_handler).with_state(state);
    let handle = tokio::spawn(async move {
        let builder =
            hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new());
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let app = app.clone();
            let builder = builder.clone();
            tokio::spawn(async move {
                if let Ok(tls_stream) = acceptor.accept(stream).await {
                    let io = hyper_util::rt::TokioIo::new(tls_stream);
                    let service = hyper_util::service::TowerToHyperService::new(app);
                    let _ = builder.serve_connection(io, service).await;
                }
            });
        }
    });
    (addr, ca_pem, handle)
}

fn query_param(uri: &Uri, key: &str) -> Option<String> {
    let url = Url::parse(&format!("https://mock.local{uri}")).ok()?;
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn sandbox_json(sb: &SandboxRecord) -> Value {
    json!({
        "id": sb.id,
        "name": sb.name,
        "status": sb.status,
        "labels": sb.labels,
    })
}

#[allow(clippy::too_many_lines)]
async fn mock_handler(
    State(shared): State<SharedMock>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let path = uri.path().to_owned();
    if path == "/redirect-target" {
        shared.lock().unwrap().redirect_target_hits += 1;
        return (StatusCode::OK, Json(json!({"sandboxes": []}))).into_response();
    }

    let stall = {
        let st = shared.lock().unwrap();
        if let Some(target) = st.redirect_to.clone() {
            return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, target)]).into_response();
        }
        let expected_auth = format!("Bearer {}", st.expected_token);
        if headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            != Some(expected_auth.as_str())
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if let Some(expected_org) = &st.expected_org
            && headers.get("x-boat-org").and_then(|v| v.to_str().ok())
                != Some(expected_org.as_str())
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        if method == Method::GET && path.starts_with("/api/v1/sandboxes/") {
            st.stall_get
        } else if method == Method::POST
            && path.starts_with("/api/v1/sandboxes/")
            && path.ends_with("/stop")
        {
            st.stall_stop
        } else {
            None
        }
    };
    if let Some(delay) = stall {
        tokio::time::sleep(delay).await;
    }

    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let mut st = shared.lock().unwrap();

    match (method.as_str(), path.as_str()) {
        ("POST", "/api/v1/sandboxes") => {
            if st.create_conflict {
                return (StatusCode::CONFLICT, Json(json!({"error": "exists"}))).into_response();
            }
            st.last_create_body = Some(body.clone());
            st.last_idempotency_key = headers
                .get("idempotency-key")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            if let Some(override_resp) = st.create_response_override.clone() {
                return (StatusCode::CREATED, Json(override_resp)).into_response();
            }
            let id = format!("sbx-{}", st.sandboxes.len() + 1);
            let name = body["name"].as_str().unwrap_or_default().to_owned();
            let labels = serde_json::from_value(body["labels"].clone()).unwrap_or_default();
            let status = st.create_status.clone();
            let record = SandboxRecord {
                id,
                name,
                status,
                labels,
                poll_statuses: VecDeque::new(),
                stay_alive_after_delete: false,
            };
            let out = sandbox_json(&record);
            st.sandboxes.push(record);
            (StatusCode::CREATED, Json(out)).into_response()
        }
        ("GET", "/api/v1/sandboxes") => {
            let cursor = query_param(&uri, "cursor");
            st.recorded_cursors.push(cursor.clone());
            st.recorded_raw_queries.push(uri.query().map(str::to_owned));
            if let Some(pages) = &st.paged_responses {
                if let Some((_, payload)) = pages.iter().find(|(c, _)| c == &cursor) {
                    return (StatusCode::OK, Json(payload.clone())).into_response();
                }
                return (
                    StatusCode::OK,
                    Json(json!({"sandboxes": [], "pageInfo": {"hasMore": false}})),
                )
                    .into_response();
            }
            let items: Vec<Value> = st.sandboxes.iter().map(sandbox_json).collect();
            (
                StatusCode::OK,
                Json(json!({"sandboxes": items, "pageInfo": {"hasMore": false}})),
            )
                .into_response()
        }
        ("GET", p) if p.starts_with("/api/v1/sandboxes/") => {
            let id = p.trim_start_matches("/api/v1/sandboxes/");
            st.get_count += 1;
            let Some(sb) = st.sandboxes.iter_mut().find(|s| s.id == id) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if let Some(next_status) = sb.poll_statuses.pop_front() {
                sb.status = next_status;
            }
            (StatusCode::OK, Json(sandbox_json(sb))).into_response()
        }
        ("POST", p) if p.starts_with("/api/v1/sandboxes/") && p.ends_with("/commands") => {
            let id = p
                .trim_start_matches("/api/v1/sandboxes/")
                .trim_end_matches("/commands")
                .to_owned();
            let detached = body["detached"].as_bool().unwrap_or(false);
            let command = body["command"].as_str().unwrap_or_default().to_owned();
            st.commands.push(RecordedCommand {
                sandbox_id: id,
                command,
                detached,
            });
            if detached {
                if let Some((code, payload)) = st.daemon_response.clone() {
                    return (code, Json(payload)).into_response();
                }
                (StatusCode::ACCEPTED, Json(json!({"status": "running"}))).into_response()
            } else {
                if let Some((code, payload)) = st.enroll_response.clone() {
                    return (code, Json(payload)).into_response();
                }
                (
                    StatusCode::OK,
                    Json(json!({"exitCode": 0, "status": "completed"})),
                )
                    .into_response()
            }
        }
        ("POST", p) if p.starts_with("/api/v1/sandboxes/") && p.ends_with("/stop") => {
            let id = p
                .trim_start_matches("/api/v1/sandboxes/")
                .trim_end_matches("/stop")
                .to_owned();
            st.stop_calls.push(id.clone());
            if let Some(code) = st.stop_status {
                return code.into_response();
            }
            if let Some(sb) = st.sandboxes.iter_mut().find(|s| s.id == id) {
                sb.status = "stopped".to_owned();
                (StatusCode::OK, Json(sandbox_json(sb))).into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
        ("DELETE", p) if p.starts_with("/api/v1/sandboxes/") => {
            let id = p.trim_start_matches("/api/v1/sandboxes/").to_owned();
            st.delete_calls.push(id.clone());
            let delete_code = st.delete_status.unwrap_or(StatusCode::NO_CONTENT);
            if let Some(pos) = st.sandboxes.iter().position(|s| s.id == id) {
                if st.sandboxes[pos].stay_alive_after_delete {
                    st.sandboxes[pos].status = "deleting".to_owned();
                } else {
                    st.sandboxes.remove(pos);
                }
                delete_code.into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gateway.example:8443".into(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTESTCA\n-----END CERTIFICATE-----\n".into(),
        token: "single-use-bootstrap-secret-token".into(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".into(),
    }
}

fn config_for(addr: SocketAddr, token_file: &Path, ca_file: &Path) -> BoatDeployConfig {
    BoatDeployConfig {
        api: Url::parse(&format!("https://127.0.0.1:{}/api/v1", addr.port())).unwrap(),
        token_file: token_file.to_path_buf(),
        ca_file: Some(ca_file.to_path_buf()),
        org: Some("acme-org".into()),
        ttl_seconds: Some(1_800),
        ready_timeout_secs: 30,
        gatehouse_bin: PathBuf::from("/usr/local/bin/gatehouse"),
        sandbox_type: Some("default".into()),
        snapshot: Some("mochiba-worker-v1".into()),
    }
}

#[test]
fn config_defaults_normalization_and_validation() {
    let minimal: BoatDeployConfig = serde_json::from_value(json!({
        "token_file": "/run/secrets/boat-token"
    }))
    .unwrap();
    assert_eq!(minimal.api.as_str(), "https://boat.dev/api/v1");
    assert_eq!(minimal.ready_timeout_secs, 90);
    assert_eq!(minimal.gatehouse_bin, Path::new("/usr/local/bin/gatehouse"));
    assert_eq!(minimal.effective_ttl_seconds(), 3_600);
    minimal.validate().unwrap();
    assert_eq!(
        minimal.normalized_base_url().unwrap().as_str(),
        "https://boat.dev/api/v1/"
    );
    assert_eq!(
        minimal
            .normalized_base_url()
            .unwrap()
            .join("sandboxes")
            .unwrap()
            .as_str(),
        "https://boat.dev/api/v1/sandboxes"
    );

    let with_slash: BoatDeployConfig = serde_json::from_value(json!({
        "api": "https://boat.dev/api/v1/",
        "token_file": "/run/secrets/boat-token"
    }))
    .unwrap();
    assert_eq!(
        with_slash
            .normalized_base_url()
            .unwrap()
            .join("sandboxes")
            .unwrap()
            .as_str(),
        "https://boat.dev/api/v1/sandboxes"
    );

    // Unknown field (including bootstrap_install_url) is rejected by deny_unknown_fields.
    let unknown: Result<BoatDeployConfig, _> = serde_json::from_value(json!({
        "token_file": "/run/secrets/boat-token",
        "bootstrap_install_url": "https://evil.example/install.sh"
    }));
    assert!(unknown.is_err());

    // Raw dot segments and WHATWG-stripped whitespace/control bypasses in api URL are rejected.
    for raw_url in [
        "https://boat.dev/api/v1/../admin",
        "https://boat.dev/api/v1/.\t./admin",
        "https://boat.dev/api/v1/.. ",
        "https://boat.dev/api/v1/\n",
    ] {
        let res: Result<BoatDeployConfig, _> = serde_json::from_value(json!({
            "api": raw_url,
            "token_file": "/run/secrets/boat-token"
        }));
        assert!(
            res.is_err(),
            "expected deserialization error for {raw_url:?}"
        );
    }

    // Invalid field values rejected by validate().
    let bad_configs = vec![
        json!({"api": "http://boat.dev/api/v1", "token_file": "/run/secrets/t"}),
        json!({"api": "https://user:pass@boat.dev/api/v1", "token_file": "/run/secrets/t"}),
        json!({"api": "https://boat.dev/api/v1?x=1", "token_file": "/run/secrets/t"}),
        json!({"api": "https://boat.dev/api/v1#frag", "token_file": "/run/secrets/t"}),
        json!({"api": "https://boat.dev/api/%2e%2e/admin", "token_file": "/run/secrets/t"}),
        json!({"token_file": "relative/token"}),
        json!({"token_file": "/run/secrets/t", "ca_file": "relative/ca.pem"}),
        json!({"token_file": "/run/secrets/t", "gatehouse_bin": "gatehouse"}),
        json!({"token_file": "/run/secrets/t", "gatehouse_bin": "/usr/bin/gatehouse;id"}),
        json!({"token_file": "/run/secrets/t", "ttl_seconds": 59}),
        json!({"token_file": "/run/secrets/t", "ttl_seconds": 86_401}),
        json!({"token_file": "/run/secrets/t", "ready_timeout_secs": 9}),
        json!({"token_file": "/run/secrets/t", "ready_timeout_secs": 301}),
        json!({"token_file": "/run/secrets/t", "org": "bad org!"}),
        json!({"token_file": "/run/secrets/t", "type": "../bad"}),
        json!({"token_file": "/run/secrets/t", "snapshot": "snap/../evil"}),
    ];
    for value in bad_configs {
        let parsed: Result<BoatDeployConfig, _> = serde_json::from_value(value.clone());
        if let Ok(cfg) = parsed {
            assert!(
                matches!(cfg.validate(), Err(DeployError::Invalid)),
                "expected invalid for {value}"
            );
        }
    }

    // RunCommandRequest Debug redacts command content.
    let req = RunCommandRequest::new(Zeroizing::new("secret-token-value".into()), false);
    let dbg = format!("{req:?}");
    assert!(!dbg.contains("secret-token-value"));
    assert!(dbg.contains("<redacted>"));
}

#[test]
fn bootstrap_scripts_are_posix_safe_and_hardened() {
    let mut cfg: BoatDeployConfig = serde_json::from_value(json!({
        "token_file": "/run/secrets/boat-token",
        "gatehouse_bin": "/opt/mochiba/bin/gatehouse"
    }))
    .unwrap();
    cfg.validate().unwrap();
    let id = Uuid::now_v7();
    let bs = sample_bootstrap();

    let enroll = bootstrap::enroll_command(&cfg, id, &bs).unwrap();
    let daemon = bootstrap::daemon_command(&cfg).unwrap();

    // Validate syntax with real POSIX /bin/sh -n.
    for (label, script) in [("enroll", enroll.as_str()), ("daemon", daemon.as_str())] {
        let status = Command::new("/bin/sh")
            .arg("-n")
            .arg("-c")
            .arg(script)
            .status()
            .unwrap();
        assert!(status.success(), "{label} script failed /bin/sh -n");
        assert!(
            !script.contains('{') && !script.contains('}'),
            "{label} script must not use bash brace expansion"
        );
    }

    // Verify all six directories created and chmod 0700, heredoc staging, chmod 0600,
    // custom gatehouse_bin invocation, and EXIT + explicit token unlink.
    for dir in [
        "/var/lib/mochiba",
        "/var/lib/mochiba/bootstrap",
        "/var/lib/mochiba-worker",
        "/var/lib/mochiba-worker/workspaces",
        "/var/lib/mochiba-worker/identity",
        "/var/lib/mochiba-worker/sessions",
    ] {
        assert!(enroll.contains(dir), "missing directory {dir}");
    }
    assert!(enroll.contains("chmod 0700 /var/lib/mochiba /var/lib/mochiba/bootstrap /var/lib/mochiba-worker /var/lib/mochiba-worker/workspaces /var/lib/mochiba-worker/identity /var/lib/mochiba-worker/sessions"));
    assert!(enroll.contains("trap 'rm -f /var/lib/mochiba/bootstrap/token' EXIT HUP INT TERM"));
    assert!(enroll.contains("<<'MOCHIBA_CA_EOF'"));
    assert!(enroll.contains("<<'MOCHIBA_CONFIG_EOF'"));
    assert!(enroll.contains("<<'MOCHIBA_TOKEN_EOF'"));
    assert!(!enroll.contains("printf"));
    assert!(enroll.contains("chmod 0600 /var/lib/mochiba/bootstrap/ca.pem"));
    assert!(enroll.contains("chmod 0600 /var/lib/mochiba/bootstrap/worker.toml"));
    assert!(enroll.contains("chmod 0600 /var/lib/mochiba/bootstrap/token"));
    assert!(enroll.contains("'/opt/mochiba/bin/gatehouse' orchestrator enroll"));
    assert!(!enroll.contains(" gatehouse orchestrator enroll"));
    assert!(enroll.ends_with("rm -f /var/lib/mochiba/bootstrap/token\n"));

    // Daemon script carries no token and invokes configured gatehouse_bin.
    assert!(!daemon.contains(&bs.token));
    assert!(!daemon.contains("MOCHIBA_TOKEN_EOF"));
    assert!(daemon.contains("exec '/opt/mochiba/bin/gatehouse' orchestrator daemon"));

    // Reject malicious endpoints and private keys.
    for bad_endpoint in [
        "http://gateway.example",
        "https://gateway.example/path?a=1",
        "https://gateway.example#frag",
        "https://user@gateway.example",
        "https://gateway.example/a'b",
        "https://gateway.example/a\"b",
        "https://gateway.example/a\\b",
        "https://gateway.example/a b",
        "https://gateway.example/\n",
    ] {
        let mut bad = sample_bootstrap();
        bad.endpoint = bad_endpoint.into();
        assert!(
            matches!(
                bootstrap::enroll_command(&cfg, id, &bad),
                Err(DeployError::Invalid)
            ),
            "expected invalid endpoint {bad_endpoint:?}"
        );
    }

    let mut with_key = sample_bootstrap();
    with_key.orchestrator_config = "BEGIN OPENSSH PRIVATE KEY".into();
    assert!(matches!(
        bootstrap::enroll_command(&cfg, id, &with_key),
        Err(DeployError::Invalid)
    ));

    cfg.gatehouse_bin = PathBuf::from("/usr/bin/gatehouse$(id)");
    assert!(matches!(
        bootstrap::enroll_command(&cfg, id, &bs),
        Err(DeployError::Invalid)
    ));
}

#[tokio::test]
async fn tls_pinning_ca_validation_http_rejection_and_redirect_refusal() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "live-token\n");
    let state = Arc::new(Mutex::new(MockState::new("live-token")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;

    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, &ca_pem).unwrap();

    // Valid matching CA connects and lists over HTTPS.
    let cfg = config_for(addr, &token_file, &ca_file);
    let client = BoatClient::connect(&cfg).await.unwrap();
    assert_eq!(client.list_managed().await.unwrap(), Vec::<Uuid>::new());

    // Mismatched CA fails TLS handshake (proves tls_built_in_root_certs(false) pinning).
    let (other_ca_pem, _, _) = generate_ca_and_leaf("other-ca");
    let other_ca_file = dir.path().join("other-ca.pem");
    fs::write(&other_ca_file, other_ca_pem).unwrap();
    let mut wrong_ca_cfg = cfg.clone();
    wrong_ca_cfg.ca_file = Some(other_ca_file);
    let wrong_client = BoatClient::connect(&wrong_ca_cfg).await.unwrap();
    assert!(matches!(
        wrong_client.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    // Invalid, empty, and oversized (> 65_536 bytes) ca_file rejected by connect().
    for (name, bytes) in [
        ("invalid.pem", b"not a pem".to_vec()),
        ("empty.pem", Vec::new()),
        ("oversized.pem", vec![b'A'; 65_537]),
    ] {
        let bad_ca = dir.path().join(name);
        fs::write(&bad_ca, bytes).unwrap();
        let mut bad_cfg = cfg.clone();
        bad_cfg.ca_file = Some(bad_ca);
        assert!(
            matches!(
                BoatClient::connect(&bad_cfg).await,
                Err(DeployError::Invalid)
            ),
            "expected Invalid for {name}"
        );
    }

    // Plain http:// URL rejected by connect().
    let mut http_cfg = cfg.clone();
    http_cfg.api = Url::parse(&format!("http://127.0.0.1:{}/api/v1", addr.port())).unwrap();
    assert!(matches!(
        BoatClient::connect(&http_cfg).await,
        Err(DeployError::Invalid)
    ));

    // 307 redirect is refused without following or forwarding Authorization.
    state.lock().unwrap().redirect_to =
        Some(format!("https://127.0.0.1:{}/redirect-target", addr.port()));
    assert!(matches!(
        client.list_managed().await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(state.lock().unwrap().redirect_target_hits, 0);

    server.abort();
}

#[tokio::test]
async fn provision_happy_path_immediate_and_polled_plus_conflict() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    state.lock().unwrap().expected_org = Some("acme-org".into());
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();

    let cfg = config_for(addr, &token_file, &ca_file);
    let bs = sample_bootstrap();

    // 1. Immediate-ready create response skips GET readiness polling.
    let id1 = Uuid::now_v7();
    cfg.provision(id1, &bs).await.unwrap();
    {
        let st = state.lock().unwrap();
        assert_eq!(st.get_count, 0, "immediate ready should skip poll GET");
        let body = st.last_create_body.as_ref().unwrap();
        assert_eq!(body["name"], Bootstrap::machine_name(id1));
        assert_eq!(body["ttlSeconds"], 1_800);
        assert_eq!(body["type"], "default");
        assert_eq!(body["snapshot"], "mochiba-worker-v1");
        assert_eq!(body["labels"][LABEL_MANAGED_BY], "gatehouse");
        assert_eq!(body["labels"][LABEL_COMPUTE_ID], id1.to_string());
        assert_eq!(
            st.last_idempotency_key.as_deref(),
            Some(Bootstrap::machine_name(id1).as_str())
        );
        assert_eq!(st.commands.len(), 2);
        assert_eq!(st.commands[0].sandbox_id, "sbx-1");
        assert!(!st.commands[0].detached);
        assert!(st.commands[0].command.contains("orchestrator enroll"));
        assert_eq!(st.commands[1].sandbox_id, "sbx-1");
        assert!(st.commands[1].detached);
        assert!(st.commands[1].command.contains("orchestrator daemon"));
        assert!(!st.commands[1].command.contains(&bs.token));
    }

    // 2. Polling transition: creating -> starting -> running.
    {
        let mut st = state.lock().unwrap();
        st.create_status = "creating".into();
        st.commands.clear();
        st.get_count = 0;
    }
    let id2 = Uuid::now_v7();
    let state_for_poll = state.clone();
    let cfg_poll = cfg.clone();
    let client = BoatClient::connect(&cfg_poll).await.unwrap().with_timings(
        Duration::from_millis(5),
        Duration::from_millis(10),
        Duration::from_secs(5),
        Duration::from_secs(2),
    );
    // Queue transition once the second sandbox is created via a small background hook:
    // Simpler: set create_status = "creating" and pre-configure poll transitions by spawning
    // or injecting via a tiny task? Even cleaner: let's watch sandboxes.len() == 2!
    let watcher = tokio::spawn(async move {
        loop {
            {
                let mut st = state_for_poll.lock().unwrap();
                if st.sandboxes.len() == 2 && st.sandboxes[1].poll_statuses.is_empty() {
                    st.sandboxes[1]
                        .poll_statuses
                        .push_back("starting".to_owned());
                    st.sandboxes[1]
                        .poll_statuses
                        .push_back("running".to_owned());
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    client.provision(&cfg_poll, id2, &bs).await.unwrap();
    watcher.await.unwrap();
    assert!(state.lock().unwrap().get_count >= 2);
    assert_eq!(state.lock().unwrap().commands.len(), 2);

    // 3. HTTP 409 Conflict on POST /sandboxes maps to DeployError::Conflict.
    state.lock().unwrap().create_conflict = true;
    assert!(matches!(
        cfg.provision(Uuid::now_v7(), &bs).await,
        Err(DeployError::Conflict)
    ));

    server.abort();
}

#[tokio::test]
async fn provision_rolls_back_on_failed_status_and_stalled_timeout() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);
    let bs = sample_bootstrap();

    // 1. Immediate "failed" status on create rolls back with stop + DELETE.
    state.lock().unwrap().create_status = "failed".into();
    assert!(matches!(
        cfg.provision(Uuid::now_v7(), &bs).await,
        Err(DeployError::Unavailable)
    ));
    {
        let st = state.lock().unwrap();
        assert_eq!(st.stop_calls.len(), 1);
        assert_eq!(st.delete_calls.len(), 1);
        assert!(st.sandboxes.is_empty());
    }

    // 2. Stalled GET exceeding remaining ready_timeout aborts promptly and rolls back.
    {
        let mut st = state.lock().unwrap();
        st.create_status = "creating".into();
        st.stall_get = Some(Duration::from_secs(5));
        st.stop_calls.clear();
        st.delete_calls.clear();
    }
    let fast_client = BoatClient::connect(&cfg).await.unwrap().with_timings(
        Duration::from_millis(5),
        Duration::from_millis(10),
        Duration::from_secs(5),
        Duration::from_millis(120),
    );
    let started = tokio::time::Instant::now();
    assert!(matches!(
        fast_client.provision(&cfg, Uuid::now_v7(), &bs).await,
        Err(DeployError::Unavailable)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stalled GET must abort at ready_timeout budget"
    );
    {
        let st = state.lock().unwrap();
        assert_eq!(st.stop_calls.len(), 1);
        assert_eq!(st.delete_calls.len(), 1);
        assert!(st.sandboxes.is_empty());
    }

    server.abort();
}

#[tokio::test]
async fn provision_rolls_back_on_enroll_and_daemon_failures() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);
    let bs = sample_bootstrap();

    // Non-zero exitCode and HTTP 500 on enroll trigger rollback.
    for enroll_resp in [
        (StatusCode::OK, json!({"exitCode": 1})),
        (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": "boom"})),
    ] {
        {
            let mut st = state.lock().unwrap();
            st.enroll_response = Some(enroll_resp);
            st.stop_calls.clear();
            st.delete_calls.clear();
        }
        assert!(matches!(
            cfg.provision(Uuid::now_v7(), &bs).await,
            Err(DeployError::Unavailable)
        ));
        assert_eq!(state.lock().unwrap().stop_calls.len(), 1);
        assert_eq!(state.lock().unwrap().delete_calls.len(), 1);
    }

    // Failed status or non-zero exitCode on detached daemon triggers rollback.
    for daemon_payload in [json!({"exitCode": 127}), json!({"status": "failed"})] {
        {
            let mut st = state.lock().unwrap();
            st.enroll_response = None;
            st.daemon_response = Some((StatusCode::OK, daemon_payload));
            st.stop_calls.clear();
            st.delete_calls.clear();
        }
        assert!(matches!(
            cfg.provision(Uuid::now_v7(), &bs).await,
            Err(DeployError::Unavailable)
        ));
        assert_eq!(state.lock().unwrap().stop_calls.len(), 1);
        assert_eq!(state.lock().unwrap().delete_calls.len(), 1);
    }

    server.abort();
}

#[tokio::test]
async fn destroy_idempotency_async_retention_and_foreign_conflict() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);

    // 1. Owned sandbox with stop returning 409 (already stopped) + DELETE + GET 404.
    let id = Uuid::now_v7();
    let mut labels = BTreeMap::new();
    labels.insert(LABEL_MANAGED_BY.into(), "gatehouse".into());
    labels.insert(LABEL_COMPUTE_ID.into(), id.to_string());
    {
        let mut st = state.lock().unwrap();
        st.stop_status = Some(StatusCode::CONFLICT);
        st.sandboxes.push(SandboxRecord {
            id: "sbx-owned".into(),
            name: Bootstrap::machine_name(id),
            status: "running".into(),
            labels: labels.clone(),
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        });
    }
    cfg.destroy(id).await.unwrap();
    // Repeated destroy is idempotent.
    cfg.destroy(id).await.unwrap();
    assert!(state.lock().unwrap().sandboxes.is_empty());

    // 2. Async deletion: DELETE 202 while follow-up GET still sees "deleting" -> Unavailable,
    // then once removed -> Ok(()).
    let async_id = Uuid::now_v7();
    let mut async_labels = BTreeMap::new();
    async_labels.insert(LABEL_MANAGED_BY.into(), "gatehouse".into());
    async_labels.insert(LABEL_COMPUTE_ID.into(), async_id.to_string());
    {
        let mut st = state.lock().unwrap();
        st.stop_status = None;
        st.delete_status = Some(StatusCode::ACCEPTED);
        st.sandboxes.push(SandboxRecord {
            id: "sbx-async".into(),
            name: Bootstrap::machine_name(async_id),
            status: "running".into(),
            labels: async_labels,
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: true,
        });
    }
    assert!(matches!(
        cfg.destroy(async_id).await,
        Err(DeployError::Unavailable)
    ));
    // Once backend finishes removing it, subsequent destroy succeeds.
    state.lock().unwrap().sandboxes.clear();
    cfg.destroy(async_id).await.unwrap();

    // 3. Foreign sandbox with contradicting mochiba.compute-id returns Conflict without deleting.
    let foreign_target = Uuid::now_v7();
    let mut foreign_labels = BTreeMap::new();
    foreign_labels.insert(LABEL_MANAGED_BY.into(), "gatehouse".into());
    foreign_labels.insert(LABEL_COMPUTE_ID.into(), Uuid::now_v7().to_string());
    {
        let mut st = state.lock().unwrap();
        st.delete_calls.clear();
        st.sandboxes.push(SandboxRecord {
            id: "sbx-foreign".into(),
            name: Bootstrap::machine_name(foreign_target),
            status: "running".into(),
            labels: foreign_labels,
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        });
    }
    assert!(matches!(
        cfg.destroy(foreign_target).await,
        Err(DeployError::Conflict)
    ));
    assert_eq!(state.lock().unwrap().delete_calls, Vec::<String>::new());
    assert_eq!(state.lock().unwrap().sandboxes.len(), 1);

    server.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn list_managed_paginates_percent_encoded_cursors_stops_on_has_more_false_and_detects_loops()
{
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);

    let id_running = Uuid::now_v7();
    let id_stopped = Uuid::now_v7();
    let id_archived = Uuid::now_v7();
    let id_gone = Uuid::now_v7();
    let id_foreign = Uuid::now_v7();
    let id_untagged = Uuid::now_v7();
    let opaque_cursor = "a+b/c=d==";

    {
        let mut st = state.lock().unwrap();
        // s5 omits labels in list summary; GET /sandboxes/s5 returns authoritative labels.
        let mut archived_labels = BTreeMap::new();
        archived_labels.insert(LABEL_MANAGED_BY.into(), "gatehouse".into());
        archived_labels.insert(LABEL_COMPUTE_ID.into(), id_archived.to_string());
        st.sandboxes.push(SandboxRecord {
            id: "s5".into(),
            name: Bootstrap::machine_name(id_archived),
            status: "archived".into(),
            labels: archived_labels,
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        });
        // s7 is genuinely untagged in both list summary and GET /sandboxes/s7.
        st.sandboxes.push(SandboxRecord {
            id: "s7".into(),
            name: Bootstrap::machine_name(id_untagged),
            status: "running".into(),
            labels: BTreeMap::new(),
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        });
        st.paged_responses = Some(vec![
            (
                None,
                json!({
                    "sandboxes": [
                        {
                            "id": "s1",
                            "name": Bootstrap::machine_name(id_running),
                            "status": "running",
                            "labels": {
                                LABEL_MANAGED_BY: "gatehouse",
                                LABEL_COMPUTE_ID: id_running.to_string()
                            }
                        },
                        {
                            "id": "s2",
                            "name": Bootstrap::machine_name(id_gone),
                            "status": "terminated"
                        },
                        {
                            "id": "s3",
                            "name": "not-mochiba-sandbox",
                            "status": "running"
                        }
                    ],
                    "pageInfo": {
                        "nextCursor": opaque_cursor,
                        "hasMore": true
                    }
                }),
            ),
            (
                Some(opaque_cursor.into()),
                json!({
                    "sandboxes": [
                        {
                            "id": "s4",
                            "name": Bootstrap::machine_name(id_stopped),
                            "status": "stopped",
                            "labels": {
                                LABEL_MANAGED_BY: "gatehouse",
                                LABEL_COMPUTE_ID: id_stopped.to_string()
                            }
                        },
                        {
                            "id": "s5",
                            "name": Bootstrap::machine_name(id_archived),
                            "status": "archived"
                        },
                        {
                            "id": "s6",
                            "name": Bootstrap::machine_name(id_foreign),
                            "status": "running",
                            "labels": {
                                LABEL_MANAGED_BY: "other-system"
                            }
                        },
                        {
                            "id": "s7",
                            "name": Bootstrap::machine_name(id_untagged),
                            "status": "running"
                        }
                    ],
                    "pageInfo": {
                        "nextCursor": "should-be-ignored-because-hasMore-false",
                        "hasMore": false
                    }
                }),
            ),
        ]);
    }

    let managed = cfg.list_managed().await.unwrap();
    let mut expected = vec![id_running, id_stopped, id_archived];
    expected.sort();
    assert_eq!(managed, expected);

    {
        let st = state.lock().unwrap();
        assert_eq!(
            st.recorded_cursors,
            vec![None, Some(opaque_cursor.to_owned())]
        );
        // Verify opaque cursor was percent-encoded in the raw query string.
        let raw_q = st.recorded_raw_queries[1].as_deref().unwrap();
        assert!(raw_q.contains("limit=100"));
        assert!(raw_q.contains("%2B") && raw_q.contains("%2F") && raw_q.contains("%3D"));
    }

    // Cursor loop returns DeployError::Unavailable.
    {
        let mut st = state.lock().unwrap();
        st.paged_responses = Some(vec![
            (
                None,
                json!({"sandboxes": [], "pageInfo": {"nextCursor": "loop-1", "hasMore": true}}),
            ),
            (
                Some("loop-1".into()),
                json!({"sandboxes": [], "pageInfo": {"nextCursor": "loop-1", "hasMore": true}}),
            ),
        ]);
    }
    assert!(matches!(
        cfg.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    server.abort();
}

#[tokio::test]
async fn token_rotation_at_request_time_and_private_file_enforcement() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "token-v1\n");
    let state = Arc::new(Mutex::new(MockState::new("token-v1")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();

    let cfg = config_for(addr, &token_file, &ca_file);
    let client = BoatClient::connect(&cfg).await.unwrap();
    assert_eq!(client.list_managed().await.unwrap(), Vec::<Uuid>::new());

    // Rotate token on disk and server without recreating BoatClient.
    state.lock().unwrap().expected_token = "token-v2".into();
    fs::write(&token_file, "token-v2\n").unwrap();
    assert_eq!(client.list_managed().await.unwrap(), Vec::<Uuid>::new());

    // World/group-readable token file (0644) is rejected by ensure_private.
    fs::set_permissions(&token_file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        client.list_managed().await,
        Err(DeployError::Invalid)
    ));

    server.abort();
}

#[tokio::test]
async fn provision_rejects_unowned_create_response_without_bootstrap_or_rollback() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);
    let bs = sample_bootstrap();
    let id = Uuid::now_v7();

    for bad_response in [
        json!({
            "id": "sbx-untagged",
            "name": Bootstrap::machine_name(id),
            "status": "running"
        }),
        json!({
            "id": "sbx-other-id",
            "name": Bootstrap::machine_name(id),
            "status": "running",
            "labels": {
                LABEL_MANAGED_BY: "gatehouse",
                LABEL_COMPUTE_ID: Uuid::now_v7().to_string()
            }
        }),
        json!({
            "id": "sbx-wrong-name",
            "name": "someone-else",
            "status": "running",
            "labels": {
                LABEL_MANAGED_BY: "gatehouse",
                LABEL_COMPUTE_ID: id.to_string()
            }
        }),
    ] {
        state.lock().unwrap().create_response_override = Some(bad_response);
        assert!(matches!(
            cfg.provision(id, &bs).await,
            Err(DeployError::Conflict)
        ));
        let st = state.lock().unwrap();
        assert_eq!(st.commands.len(), 0);
        assert_eq!(st.stop_calls, Vec::<String>::new());
        assert_eq!(st.delete_calls, Vec::<String>::new());
    }

    server.abort();
}

#[tokio::test]
async fn rollback_still_deletes_when_stop_stalls_past_half_budget() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    {
        let mut st = state.lock().unwrap();
        st.enroll_response = Some((StatusCode::OK, json!({"exitCode": 1})));
        st.stall_stop = Some(Duration::from_secs(5));
    }
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);
    let bs = sample_bootstrap();

    let client = BoatClient::connect(&cfg).await.unwrap().with_timings(
        Duration::from_millis(5),
        Duration::from_millis(10),
        Duration::from_millis(240),
        Duration::from_secs(2),
    );
    let started = tokio::time::Instant::now();
    assert!(matches!(
        client.provision(&cfg, Uuid::now_v7(), &bs).await,
        Err(DeployError::Unavailable)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "rollback must not wait for 5s stop stall"
    );
    let st = state.lock().unwrap();
    assert_eq!(st.delete_calls, vec!["sbx-1".to_owned()]);
    assert!(st.sandboxes.is_empty());

    server.abort();
}

#[tokio::test]
async fn destroy_fail_closed_prevalidates_all_matches_and_maps_transition_conflicts() {
    let dir = TempDir::new().unwrap();
    let token_file = write_private_file(&dir, "token", "boat-secret");
    let state = Arc::new(Mutex::new(MockState::new("boat-secret")));
    let (addr, ca_pem, server) = spawn_https_mock(state.clone()).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();
    let cfg = config_for(addr, &token_file, &ca_file);

    // 1. Untagged sandbox matching name is rejected with Conflict without stop/delete.
    let untagged_id = Uuid::now_v7();
    state.lock().unwrap().sandboxes.push(SandboxRecord {
        id: "sbx-untagged".into(),
        name: Bootstrap::machine_name(untagged_id),
        status: "running".into(),
        labels: BTreeMap::new(),
        poll_statuses: VecDeque::new(),
        stay_alive_after_delete: false,
    });
    assert!(matches!(
        cfg.destroy(untagged_id).await,
        Err(DeployError::Conflict)
    ));
    assert_eq!(state.lock().unwrap().stop_calls, Vec::<String>::new());
    assert_eq!(state.lock().unwrap().delete_calls, Vec::<String>::new());

    // 2. Two matches (first owned, second untagged): neither is mutated before returning Conflict.
    let dup_id = Uuid::now_v7();
    let mut owned_labels = BTreeMap::new();
    owned_labels.insert(LABEL_MANAGED_BY.into(), "gatehouse".into());
    owned_labels.insert(LABEL_COMPUTE_ID.into(), dup_id.to_string());
    {
        let mut st = state.lock().unwrap();
        st.sandboxes.clear();
        st.sandboxes.push(SandboxRecord {
            id: "sbx-dup-owned".into(),
            name: Bootstrap::machine_name(dup_id),
            status: "running".into(),
            labels: owned_labels.clone(),
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        });
        st.sandboxes.push(SandboxRecord {
            id: "sbx-dup-foreign".into(),
            name: Bootstrap::machine_name(dup_id),
            status: "running".into(),
            labels: BTreeMap::new(),
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        });
    }
    assert!(matches!(
        cfg.destroy(dup_id).await,
        Err(DeployError::Conflict)
    ));
    assert_eq!(state.lock().unwrap().stop_calls, Vec::<String>::new());
    assert_eq!(state.lock().unwrap().delete_calls, Vec::<String>::new());

    // 3. Transitioning status ("stopping" / "deleting") returns Unavailable without stop/delete.
    for status in ["stopping", "deleting"] {
        {
            let mut st = state.lock().unwrap();
            st.sandboxes = vec![SandboxRecord {
                id: "sbx-trans".into(),
                name: Bootstrap::machine_name(dup_id),
                status: status.into(),
                labels: owned_labels.clone(),
                poll_statuses: VecDeque::new(),
                stay_alive_after_delete: false,
            }];
        }
        assert!(matches!(
            cfg.destroy(dup_id).await,
            Err(DeployError::Unavailable)
        ));
        assert_eq!(state.lock().unwrap().stop_calls, Vec::<String>::new());
        assert_eq!(state.lock().unwrap().delete_calls, Vec::<String>::new());
    }

    // 4. DELETE returning 409 Conflict on a verified owned sandbox maps to Unavailable.
    {
        let mut st = state.lock().unwrap();
        st.sandboxes = vec![SandboxRecord {
            id: "sbx-409".into(),
            name: Bootstrap::machine_name(dup_id),
            status: "stopped".into(),
            labels: owned_labels,
            poll_statuses: VecDeque::new(),
            stay_alive_after_delete: false,
        }];
        st.delete_status = Some(StatusCode::CONFLICT);
    }
    assert!(matches!(
        cfg.destroy(dup_id).await,
        Err(DeployError::Unavailable)
    ));

    server.abort();
}

#[tokio::test]
async fn token_symlink_and_fifo_files_rejected_without_blocking() {
    let dir = TempDir::new().unwrap();
    let real_token = write_private_file(&dir, "real-token", "secret-v1\n");
    let state = Arc::new(Mutex::new(MockState::new("secret-v1")));
    let (addr, ca_pem, server) = spawn_https_mock(state).await;
    let ca_file = dir.path().join("ca.pem");
    fs::write(&ca_file, ca_pem).unwrap();

    // 1. Symlink at token_file is rejected via O_NOFOLLOW.
    let link_path = dir.path().join("token-link");
    std::os::unix::fs::symlink(&real_token, &link_path).unwrap();
    let link_cfg = config_for(addr, &link_path, &ca_file);
    let link_client = BoatClient::connect(&link_cfg).await.unwrap();
    assert!(matches!(
        link_client.list_managed().await,
        Err(DeployError::Invalid)
    ));

    // 2. Named pipe (FIFO) at token_file is rejected promptly without blocking.
    let token_fifo = dir.path().join("token.fifo");
    assert!(
        Command::new("mkfifo")
            .arg("-m")
            .arg("0600")
            .arg(&token_fifo)
            .status()
            .unwrap()
            .success()
    );
    let fifo_token_cfg = config_for(addr, &token_fifo, &ca_file);
    let fifo_client = BoatClient::connect(&fifo_token_cfg).await.unwrap();
    let res = tokio::time::timeout(Duration::from_secs(2), fifo_client.list_managed())
        .await
        .expect("token FIFO must not block");
    assert!(matches!(res, Err(DeployError::Invalid)));

    // 3. Named pipe (FIFO) at ca_file is rejected promptly without blocking.
    let ca_fifo = dir.path().join("ca.fifo");
    assert!(
        Command::new("mkfifo")
            .arg("-m")
            .arg("0600")
            .arg(&ca_fifo)
            .status()
            .unwrap()
            .success()
    );
    let fifo_ca_cfg = config_for(addr, &real_token, &ca_fifo);
    let ca_res = tokio::time::timeout(Duration::from_secs(2), BoatClient::connect(&fifo_ca_cfg))
        .await
        .expect("CA FIFO must not block");
    assert!(matches!(ca_res, Err(DeployError::Invalid)));

    server.abort();
}
