use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use gatehouse_wire::{HarnessKind, RuntimeCapability};
use orch_runtime::{
    BackendKind, ExecutionBackend, HarnessAuthFile, LaunchSpec, Mount, NetworkPolicy,
    PersistedRuntimeIdentity, ProcessExit, ProcessInspection, ProcessSignal, PublishedPort,
    ResourceLimits, RuntimeError, RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
    SecretString,
};
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::manifests::{
    INSTANCE_LABEL, MANAGED_BY_LABEL, MANAGED_BY_VALUE, POD_LABEL, RUNTIME_LABEL, RUNTIME_VALUE,
    secret_env_key,
};
use crate::{KubernetesBackend, KubernetesBackendConfig, PodDnsPolicy};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

fn pinned_image(ch: char) -> String {
    format!(
        "registry.example.invalid/harness@sha256:{}",
        ch.to_string().repeat(64)
    )
}

fn base_config(api_url: String, dir: &Path) -> KubernetesBackendConfig {
    let token_file = dir.join("token");
    let ca_file = dir.join("ca.crt");
    if !token_file.exists() {
        std::fs::write(&token_file, "token-v1\n").unwrap();
    }
    if !ca_file.exists() {
        std::fs::write(&ca_file, "unused-in-http-test").unwrap();
    }
    KubernetesBackendConfig {
        api_url,
        namespace: "gatehouse-sessions".into(),
        token_file,
        ca_file,
        default_image: Some(pinned_image('a')),
        default_limits: ResourceLimits {
            memory_bytes: Some(2 * 1024 * 1024 * 1024),
            cpu_cores: Some(1.5),
            pids: None,
        },
        ephemeral_storage_bytes: 512 * 1024 * 1024,
        tmpfs_bytes: 64 * 1024 * 1024,
        runtime_class_name: None,
        service_account_name: None,
        dns_policy: PodDnsPolicy::ClusterFirst,
        dns_nameservers: Vec::new(),
        dns_searches: Vec::new(),
        image_pull_secrets: Vec::new(),
        active_deadline_seconds: Some(3_600),
        termination_grace_seconds: 30,
        startup_timeout: Duration::from_secs(5),
        destroy_timeout: Duration::from_secs(5),
        poll_interval: Duration::from_millis(10),
        is_network_policy_enforcement_enabled: false,
        is_network_policy_cluster_dns_allowed: true,
        is_exec_pty_enabled: true,
        is_port_forward_enabled: true,
        workspace_secret_max_bytes: 786_432,
    }
}

fn valid_launch_spec() -> LaunchSpec {
    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 10_001,
        gid: 10_001,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(pinned_image('b'));
    spec
}

#[derive(Clone)]
struct StoredPod {
    uid: String,
    manifest: Value,
    phase: String,
    exit_code: Option<i32>,
    signal: Option<i32>,
    delete_polls_remaining: usize,
}

#[derive(Clone)]
struct StoredSecret {
    uid: String,
    manifest: Value,
}

#[derive(Clone)]
struct InitialPodPhase {
    phase: String,
    exit_code: Option<i32>,
    signal: Option<i32>,
}

#[derive(Clone, Default)]
struct MockCluster {
    expected_token: Arc<Mutex<String>>,
    pods: Arc<Mutex<BTreeMap<String, StoredPod>>>,
    secrets: Arc<Mutex<BTreeMap<String, StoredSecret>>>,
    network_policies: Arc<Mutex<BTreeMap<String, StoredSecret>>>,
    lifecycle_log: Arc<Mutex<Vec<String>>>,
    deny_network_policy_dry_run: Arc<Mutex<bool>>,
    pod_logs: Arc<Mutex<BTreeMap<String, String>>>,
    delete_requests: Arc<Mutex<Vec<(String, String, Value)>>>,
    seen_tokens: Arc<Mutex<Vec<String>>>,
    fail_pod_create: Arc<Mutex<bool>>,
    ambiguous_pod_create: Arc<Mutex<bool>>,
    fail_next_pod_delete: Arc<Mutex<bool>>,
    fail_next_secret_delete: Arc<Mutex<bool>>,
    initial_pod_phase: Arc<Mutex<Option<InitialPodPhase>>>,
    attach_returns_400_and_exits: Arc<Mutex<bool>>,
    attach_requests: Arc<AtomicUsize>,
    request_count: Arc<AtomicUsize>,
    next_uid: Arc<AtomicUsize>,
}

impl MockCluster {
    fn new(token: &str) -> Self {
        Self {
            expected_token: Arc::new(Mutex::new(token.to_owned())),
            ..Self::default()
        }
    }

    async fn set_expected_token(&self, token: &str) {
        *self.expected_token.lock().await = token.to_owned();
    }

    async fn spawn_server(&self) -> (String, tokio::task::JoinHandle<()>) {
        let app = self.router();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), handle)
    }

    fn router(&self) -> Router {
        Router::new()
            .route(
                "/api/v1/namespaces/{ns}/secrets",
                post(create_secret_handler),
            )
            .route(
                "/api/v1/namespaces/{ns}/secrets/{name}",
                get(get_secret_handler).delete(delete_secret_handler),
            )
            .route("/api/v1/namespaces/{ns}/pods", post(create_pod_handler))
            .route(
                "/api/v1/namespaces/{ns}/pods/{name}",
                get(get_pod_handler).delete(delete_pod_handler),
            )
            .route(
                "/api/v1/namespaces/{ns}/pods/{name}/attach",
                get(attach_fallback_handler),
            )
            .route(
                "/api/v1/namespaces/{ns}/pods/{name}/log",
                get(get_pod_log_handler),
            )
            .route(
                "/apis/networking.k8s.io/v1/namespaces/{ns}/networkpolicies",
                get(list_np_handler).post(create_np_handler),
            )
            .route(
                "/apis/networking.k8s.io/v1/namespaces/{ns}/networkpolicies/{name}",
                get(get_np_handler).delete(delete_np_handler),
            )
            .with_state(self.clone())
    }
}

async fn check_auth(cluster: &MockCluster, headers: &HeaderMap) -> Result<(), StatusCode> {
    cluster.request_count.fetch_add(1, Ordering::SeqCst);
    let expected = format!("Bearer {}", cluster.expected_token.lock().await);
    let got = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    cluster.seen_tokens.lock().await.push(got.clone());
    if got != expected {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

async fn create_secret_handler(
    State(cluster): State<MockCluster>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    let name = body["metadata"]["name"]
        .as_str()
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_owned();
    let uid = format!(
        "secret-uid-{}",
        cluster.next_uid.fetch_add(1, Ordering::SeqCst) + 1
    );
    cluster.secrets.lock().await.insert(
        name.clone(),
        StoredSecret {
            uid: uid.clone(),
            manifest: body.clone(),
        },
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "metadata": {
                "name": name,
                "uid": uid,
                "labels": body["metadata"]["labels"],
            }
        })),
    ))
}

async fn get_secret_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    let guard = cluster.secrets.lock().await;
    let Some(secret) = guard.get(&name) else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok((
        StatusCode::OK,
        Json(json!({
            "metadata": {
                "name": name,
                "uid": secret.uid,
                "labels": secret.manifest["metadata"]["labels"],
            }
        })),
    ))
}

async fn delete_secret_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<StatusCode, StatusCode> {
    check_auth(&cluster, &headers).await?;
    let mut fail_once = cluster.fail_next_secret_delete.lock().await;
    if *fail_once {
        *fail_once = false;
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    drop(fail_once);
    cluster
        .delete_requests
        .lock()
        .await
        .push(("secrets".into(), name.clone(), body.clone()));
    let mut guard = cluster.secrets.lock().await;
    let Some(secret) = guard.get(&name) else {
        return Err(StatusCode::NOT_FOUND);
    };
    if body["preconditions"]["uid"].as_str() != Some(secret.uid.as_str()) {
        return Err(StatusCode::CONFLICT);
    }
    guard.remove(&name);
    Ok(StatusCode::OK)
}

async fn create_pod_handler(
    State(cluster): State<MockCluster>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    if *cluster.fail_pod_create.lock().await {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let name = body["metadata"]["name"]
        .as_str()
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_owned();
    cluster
        .lifecycle_log
        .lock()
        .await
        .push(format!("create:pod:{name}"));
    let uid = format!(
        "pod-uid-{}",
        cluster.next_uid.fetch_add(1, Ordering::SeqCst) + 1
    );
    let initial = cluster
        .initial_pod_phase
        .lock()
        .await
        .clone()
        .unwrap_or_else(|| InitialPodPhase {
            phase: "Running".into(),
            exit_code: None,
            signal: None,
        });
    cluster.pods.lock().await.insert(
        name.clone(),
        StoredPod {
            uid: uid.clone(),
            manifest: body.clone(),
            phase: initial.phase,
            exit_code: initial.exit_code,
            signal: initial.signal,
            delete_polls_remaining: 0,
        },
    );
    if *cluster.ambiguous_pod_create.lock().await {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "metadata": {
                "name": name,
                "uid": uid,
                "labels": body["metadata"]["labels"],
            },
            "status": { "phase": "Pending" }
        })),
    ))
}

async fn get_pod_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    let mut guard = cluster.pods.lock().await;
    let Some(pod) = guard.get_mut(&name) else {
        return Err(StatusCode::NOT_FOUND);
    };
    let status = if let Some(code) = pod.exit_code {
        json!({
            "phase": if code == 0 { "Succeeded" } else { "Failed" },
            "containerStatuses": [{
                "name": "harness",
                "state": { "terminated": { "exitCode": code, "signal": pod.signal } }
            }]
        })
    } else {
        json!({
            "phase": pod.phase,
            "containerStatuses": [{
                "name": "harness",
                "state": { "running": {} }
            }]
        })
    };
    let payload = json!({
        "metadata": {
            "name": name,
            "uid": pod.uid,
            "labels": pod.manifest["metadata"]["labels"],
        },
        "status": status,
    });
    if pod.delete_polls_remaining > 0 {
        pod.delete_polls_remaining -= 1;
        if pod.delete_polls_remaining == 0 {
            guard.remove(&name);
        }
    }
    Ok((StatusCode::OK, Json(payload)))
}

async fn delete_pod_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<StatusCode, StatusCode> {
    check_auth(&cluster, &headers).await?;
    let mut fail_once = cluster.fail_next_pod_delete.lock().await;
    if *fail_once {
        *fail_once = false;
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    drop(fail_once);
    cluster
        .delete_requests
        .lock()
        .await
        .push(("pods".into(), name.clone(), body.clone()));
    cluster
        .lifecycle_log
        .lock()
        .await
        .push(format!("delete:pod:{name}"));
    let mut guard = cluster.pods.lock().await;
    let Some(pod) = guard.get_mut(&name) else {
        return Err(StatusCode::NOT_FOUND);
    };
    if body["preconditions"]["uid"].as_str() != Some(pod.uid.as_str()) {
        return Err(StatusCode::CONFLICT);
    }
    if pod.delete_polls_remaining > 0 {
        return Ok(StatusCode::ACCEPTED);
    }
    guard.remove(&name);
    Ok(StatusCode::OK)
}

async fn attach_fallback_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> StatusCode {
    if check_auth(&cluster, &headers).await.is_err() {
        return StatusCode::UNAUTHORIZED;
    }
    cluster.attach_requests.fetch_add(1, Ordering::SeqCst);
    if *cluster.attach_returns_400_and_exits.lock().await {
        if let Some(pod) = cluster.pods.lock().await.get_mut(&name) {
            pod.phase = "Failed".into();
            pod.exit_code = Some(1);
        }
        return StatusCode::BAD_REQUEST;
    }
    StatusCode::NOT_FOUND
}

async fn get_pod_log_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<(StatusCode, String), StatusCode> {
    check_auth(&cluster, &headers).await?;
    let logs = cluster.pod_logs.lock().await;
    let content = logs
        .get(&name)
        .cloned()
        .unwrap_or_else(|| "hello-from-pod-log\n".into());
    Ok((StatusCode::OK, content))
}

#[test]
fn config_validation_enforces_https_dns_limits_and_pinned_images() {
    let dir = tempfile::TempDir::new().unwrap();
    let valid = base_config("https://k8s.example.invalid:6443".into(), dir.path());
    valid.ensure_valid().unwrap();

    for mut bad in [
        {
            let mut c = valid.clone();
            c.api_url = "http://k8s.example.invalid:6443".into();
            c
        },
        {
            let mut c = valid.clone();
            c.api_url = "https://user:pass@k8s.example.invalid:6443".into();
            c
        },
        {
            let mut c = valid.clone();
            c.api_url = "https://k8s.example.invalid:6443/prefix".into();
            c
        },
        {
            let mut c = valid.clone();
            c.namespace = "Bad_Namespace".into();
            c
        },
        {
            let mut c = valid.clone();
            c.token_file = PathBuf::from("relative/token");
            c
        },
        {
            let mut c = valid.clone();
            c.ca_file = PathBuf::from("relative/ca.crt");
            c
        },
        {
            let mut c = valid.clone();
            c.default_image = Some("agent:latest".into());
            c
        },
        {
            let mut c = valid.clone();
            c.dns_policy = PodDnsPolicy::None;
            c
        },
        {
            let mut c = valid.clone();
            c.dns_nameservers = vec!["not-an-ip".into()];
            c
        },
        {
            let mut c = valid.clone();
            c.default_limits.pids = Some(128);
            c
        },
        {
            let mut c = valid.clone();
            c.ephemeral_storage_bytes = 0;
            c
        },
        {
            let mut c = valid.clone();
            c.termination_grace_seconds = 0;
            c
        },
    ] {
        assert!(bad.ensure_valid().is_err());
        bad.active_deadline_seconds = Some(0);
        assert!(bad.ensure_valid().is_err());
    }
}

#[tokio::test]
async fn https_end_to_end_verifies_multi_cert_ca_bundle_and_rejects_untrusted_ca() {
    let dir = tempfile::TempDir::new().unwrap();
    let server_cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let other_cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let (addr, server) = spawn_https_not_found_server(&server_cert).await;

    // Multi-cert CA bundle (unrelated cert + real server CA) must be accepted.
    let bundle_path = dir.path().join("bundle.crt");
    let bundle = format!("{}\n{}", other_cert.cert.pem(), server_cert.cert.pem());
    std::fs::write(&bundle_path, bundle).unwrap();
    let mut cfg = base_config(format!("https://{addr}"), dir.path());
    cfg.ca_file = bundle_path;
    let trusted = KubernetesBackend::new(cfg.clone()).unwrap();
    let pid = RuntimeProcessId::parse("k8s:gatehouse-sessions/gatehouse-tls").unwrap();
    assert_eq!(
        trusted.inspect(&pid).await.unwrap(),
        ProcessInspection::Missing
    );

    // Untrusted CA bundle must fail TLS verification (built-in roots disabled).
    let untrusted_path = dir.path().join("untrusted.crt");
    std::fs::write(&untrusted_path, other_cert.cert.pem()).unwrap();
    cfg.ca_file = untrusted_path;
    let untrusted = KubernetesBackend::new(cfg).unwrap();
    assert!(untrusted.inspect(&pid).await.is_err());

    // Malformed bearer token containing whitespace must be rejected before sending.
    std::fs::write(dir.path().join("token"), "bad token\n").unwrap();
    assert!(trusted.inspect(&pid).await.is_err());
    server.abort();
}

async fn spawn_https_not_found_server(
    cert: &rcgen::CertifiedKey<rcgen::KeyPair>,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let cert_der = rustls::pki_types::CertificateDer::from(cert.cert.der().to_vec());
    let key_der =
        rustls::pki_types::PrivateKeyDer::try_from(cert.signing_key.serialize_der()).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let mut buf = [0u8; 2048];
                let _ = tls.read(&mut buf).await;
                let resp =
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                let _ = tls.write_all(resp.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (addr, handle)
}

#[tokio::test]
async fn capabilities_and_fail_closed_enforcement_never_contact_api() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    assert_eq!(backend.kind(), BackendKind::Kubernetes);
    assert_eq!(
        backend.capabilities(),
        BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
        ])
    );

    for capability in [
        RuntimeCapability::Pty,
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::SecretIsolation,
        RuntimeCapability::NetworkIsolation,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::TlsInterception,
        RuntimeCapability::ServiceTunnels,
        RuntimeCapability::DurableReattachment,
    ] {
        let mut spec = valid_launch_spec();
        spec.required_capabilities.insert(capability);
        assert!(matches!(
            backend.spawn(spec).await,
            Err(RuntimeError::Unsupported(_))
        ));
    }

    for policy in [NetworkPolicy::None, NetworkPolicy::Loopback] {
        let mut spec = valid_launch_spec();
        spec.network = policy;
        assert!(matches!(
            backend.spawn(spec).await,
            Err(RuntimeError::Unsupported(_))
        ));
    }

    assert_unsupported_spec_fields(&backend).await;
    assert_eq!(cluster.request_count.load(Ordering::SeqCst), 0);
    server.abort();
}

async fn assert_unsupported_spec_fields(backend: &KubernetesBackend) {
    let mut current = valid_launch_spec();
    current.identity = RuntimeIdentity::Current;
    assert!(backend.spawn(current).await.is_err());

    let mut root_uid = valid_launch_spec();
    root_uid.identity = RuntimeIdentity::Unix {
        uid: 0,
        gid: 10_001,
        supplementary_groups: Vec::new(),
    };
    assert!(backend.spawn(root_uid).await.is_err());

    let mut host_mount = valid_launch_spec();
    host_mount.mounts.push(Mount {
        source: PathBuf::from("/etc"),
        target: PathBuf::from("/mnt/etc"),
        is_read_only: true,
    });
    assert!(matches!(
        backend.spawn(host_mount).await,
        Err(RuntimeError::Unsupported(_))
    ));

    let mut published = valid_launch_spec();
    published.published_ports.push(PublishedPort {
        name: "opencode-http".into(),
        container_port: 4096,
    });
    assert!(matches!(
        backend.spawn(published).await,
        Err(RuntimeError::Unsupported(_))
    ));

    let mut bad_auth = valid_launch_spec();
    bad_auth.auth_files.push(HarnessAuthFile {
        harness: HarnessKind::OpenCode,
        content: SecretString::new("{}"),
    });
    assert!(backend.spawn(bad_auth).await.is_err());

    let mut pids = valid_launch_spec();
    pids.resource_limits.pids = Some(64);
    assert!(matches!(
        backend.spawn(pids).await,
        Err(RuntimeError::Unsupported(_))
    ));

    assert!(matches!(
        backend
            .host_identity(&RuntimeIdentity::Unix {
                uid: 10_001,
                gid: 10_001,
                supplementary_groups: Vec::new(),
            })
            .await,
        Err(RuntimeError::Unsupported(_))
    ));
}

#[tokio::test]
async fn spawn_creates_hardened_pod_and_secret_and_supports_full_lifecycle() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.runtime_class_name = Some("gvisor".into());
    cfg.service_account_name = Some("gatehouse-harness".into());
    cfg.dns_policy = PodDnsPolicy::None;
    cfg.dns_nameservers = vec!["10.96.0.10".into()];
    cfg.dns_searches = vec!["gatehouse-sessions.svc.cluster.local".into()];
    cfg.image_pull_secrets = vec!["registry-pull".into()];
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let mut spec = valid_launch_spec();
    spec.arguments = vec!["exec".into(), "--json".into()];
    spec.environment
        .insert_plain("GATEHOUSE_MODE", "test")
        .unwrap();
    // 256-byte env name verifies indexed Secret keys stay well under Kubernetes' 253-byte limit.
    let long_env_name = "A".repeat(256);
    spec.environment
        .insert_secret(long_env_name, "super-secret-value")
        .unwrap();
    spec.auth_files.push(HarnessAuthFile {
        harness: HarnessKind::Claude,
        content: SecretString::new(
            r#"{"claudeAiOauth":{"accessToken":"tok","scopes":["user:inference"]}}"#,
        ),
    });

    let process = backend.spawn(spec).await.unwrap();
    let id = process.id().clone();
    let persisted = process.persisted_identity();
    persisted.ensure_valid().unwrap();
    let PersistedRuntimeIdentity::KubernetesPod {
        namespace,
        pod_name,
        pod_uid,
        secret_name,
        ..
    } = persisted
    else {
        panic!("expected KubernetesPod persisted identity");
    };
    assert_eq!(namespace, "gatehouse-sessions");
    let secret_name = secret_name.expect("secret should be created");
    assert_hardened_manifests(&cluster, &pod_name, &pod_uid, &secret_name).await;

    let output = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(output.as_ref(), b"hello-from-pod-log\n");
    assert!(matches!(
        process.write_stdin(b"ping").await,
        Err(RuntimeError::Unsupported(_))
    ));

    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Running
    );
    {
        let mut pods = cluster.pods.lock().await;
        let pod = pods.get_mut(&pod_name).unwrap();
        pod.exit_code = Some(0);
        pod.signal = Some(0);
    }
    let expected_exit = ProcessExit {
        code: Some(0),
        signal: None,
        is_success: true,
    };
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Exited(expected_exit)
    );
    assert_eq!(process.wait().await.unwrap(), expected_exit);

    backend.destroy(&id).await.unwrap();
    assert!(cluster.pods.lock().await.is_empty());
    assert!(cluster.secrets.lock().await.is_empty());
    let deletes = cluster.delete_requests.lock().await;
    assert_eq!(deletes[0].2["gracePeriodSeconds"], json!(1));
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Missing
    );
    server.abort();
}

async fn assert_hardened_manifests(
    cluster: &MockCluster,
    pod_name: &str,
    pod_uid: &str,
    secret_name: &str,
) {
    let secrets = cluster.secrets.lock().await;
    let stored_secret = secrets.get(secret_name).unwrap();
    assert_eq!(stored_secret.manifest["immutable"], json!(true));
    assert_eq!(stored_secret.manifest["type"], json!("Opaque"));
    assert_eq!(
        stored_secret.manifest["metadata"]["labels"][MANAGED_BY_LABEL],
        json!(MANAGED_BY_VALUE)
    );
    assert_eq!(
        stored_secret.manifest["metadata"]["labels"][POD_LABEL],
        json!(pod_name)
    );
    assert_eq!(
        stored_secret.manifest["stringData"][secret_env_key(0)],
        json!("super-secret-value")
    );
    drop(secrets);

    let pods = cluster.pods.lock().await;
    let stored_pod = pods.get(pod_name).unwrap();
    assert_eq!(stored_pod.uid, pod_uid);
    let manifest_text = stored_pod.manifest.to_string();
    assert!(!manifest_text.contains("super-secret-value"));
    assert!(!manifest_text.contains("hostPath"));
    let pod_spec = &stored_pod.manifest["spec"];
    assert_eq!(pod_spec["restartPolicy"], json!("Never"));
    assert_eq!(pod_spec["automountServiceAccountToken"], json!(false));
    assert_eq!(pod_spec["enableServiceLinks"], json!(false));
    assert_eq!(pod_spec["hostNetwork"], json!(false));
    assert_eq!(pod_spec["runtimeClassName"], json!("gvisor"));
    assert_eq!(pod_spec["dnsPolicy"], json!("None"));
    assert_eq!(pod_spec["dnsConfig"]["nameservers"], json!(["10.96.0.10"]));
    assert_eq!(pod_spec["securityContext"]["runAsNonRoot"], json!(true));
    // Verify initContainer stages auth from group-readable 0o440 (288) Secret volume into emptyDir.
    let init = &pod_spec["initContainers"][0];
    assert_eq!(init["name"], json!("stage-auth"));
    assert_eq!(init["securityContext"]["runAsNonRoot"], json!(true));
    assert_eq!(
        init["securityContext"]["readOnlyRootFilesystem"],
        json!(true)
    );
    assert_eq!(
        init["securityContext"]["capabilities"]["drop"],
        json!(["ALL"])
    );
    let auth_vol = pod_spec["volumes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "auth")
        .unwrap();
    assert_eq!(auth_vol["secret"]["defaultMode"], json!(0o440));
    assert_eq!(auth_vol["secret"]["items"][0]["mode"], json!(0o440));
    let container = &pod_spec["containers"][0];
    assert_eq!(
        container["securityContext"]["readOnlyRootFilesystem"],
        json!(true)
    );
    assert_eq!(container["resources"]["limits"]["cpu"], json!("1500m"));
}

#[tokio::test]
async fn fast_exiting_pod_and_attach_400_race_fall_back_to_log() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    *cluster.initial_pod_phase.lock().await = Some(InitialPodPhase {
        phase: "Succeeded".into(),
        exit_code: Some(0),
        signal: Some(0),
    });
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let process = backend.spawn(valid_launch_spec()).await.unwrap();
    assert_eq!(cluster.attach_requests.load(Ordering::SeqCst), 0);
    let out = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(out.as_ref(), b"hello-from-pod-log\n");
    assert_eq!(
        process.wait().await.unwrap(),
        ProcessExit {
            code: Some(0),
            signal: None,
            is_success: true,
        }
    );
    backend.destroy(process.id()).await.unwrap();

    // Now test the race where pod is Running at startup, then exits when /attach returns 400.
    *cluster.initial_pod_phase.lock().await = Some(InitialPodPhase {
        phase: "Running".into(),
        exit_code: None,
        signal: None,
    });
    *cluster.attach_returns_400_and_exits.lock().await = true;
    let process = backend.spawn(valid_launch_spec()).await.unwrap();
    assert_eq!(cluster.attach_requests.load(Ordering::SeqCst), 1);
    let out = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(out.as_ref(), b"hello-from-pod-log\n");
    assert_eq!(
        process.wait().await.unwrap(),
        ProcessExit {
            code: Some(1),
            signal: None,
            is_success: false,
        }
    );
    backend.destroy(process.id()).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn projected_service_account_token_rotates_between_requests() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let cfg = base_config(base, dir.path());
    let token_file = cfg.token_file.clone();
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let process = backend.spawn(valid_launch_spec()).await.unwrap();
    let id = process.id().clone();

    std::fs::write(&token_file, "token-v2\n").unwrap();
    cluster.set_expected_token("token-v2").await;

    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Running
    );
    backend.destroy(&id).await.unwrap();

    let seen = cluster.seen_tokens.lock().await;
    assert!(seen.iter().any(|t| t == "Bearer token-v1"));
    assert!(seen.iter().any(|t| t == "Bearer token-v2"));
    server.abort();
}

#[tokio::test]
async fn pod_creation_and_ambiguous_create_failures_roll_back_resources() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    *cluster.fail_pod_create.lock().await = true;
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let mut spec = valid_launch_spec();
    spec.environment
        .insert_secret("TOKEN", "rollback-me")
        .unwrap();
    assert!(backend.spawn(spec.clone()).await.is_err());
    assert!(cluster.secrets.lock().await.is_empty());

    // Ambiguous failure: server stored the pod, then returned HTTP 500. Both pod and secret must roll back.
    *cluster.fail_pod_create.lock().await = false;
    *cluster.ambiguous_pod_create.lock().await = true;
    assert!(backend.spawn(spec).await.is_err());
    assert!(cluster.pods.lock().await.is_empty());
    assert!(cluster.secrets.lock().await.is_empty());
    server.abort();
}

#[tokio::test]
async fn destroy_retry_preserves_tracking_and_untracked_destroy_cleans_derived_secret() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let mut spec = valid_launch_spec();
    spec.environment
        .insert_secret("TOKEN", "keep-until-deleted")
        .unwrap();
    let process = backend.spawn(spec).await.unwrap();
    let id = process.id().clone();

    let PersistedRuntimeIdentity::KubernetesPod { pod_uid, .. } = process.persisted_identity()
    else {
        panic!("expected KubernetesPod");
    };

    // First destroy fails transiently on both pod and secret; retry must still carry UID & secret.
    *cluster.fail_next_pod_delete.lock().await = true;
    *cluster.fail_next_secret_delete.lock().await = true;
    assert!(backend.destroy(&id).await.is_err());
    assert!(!cluster.pods.lock().await.is_empty());
    assert!(!cluster.secrets.lock().await.is_empty());

    backend.destroy(&id).await.unwrap();
    assert!(cluster.pods.lock().await.is_empty());
    assert!(cluster.secrets.lock().await.is_empty());
    let deletes = cluster.delete_requests.lock().await;
    assert!(deletes.iter().any(|(kind, _, body)| {
        kind == "pods" && body["preconditions"]["uid"] == json!(pod_uid)
    }));
    assert!(deletes.iter().any(|(kind, _, _)| kind == "secrets"));
    drop(deletes);

    // Untracked destroy must derive gatehouse-sec-{short} and delete the owned secret too.
    let pod_name = "gatehouse-01960000000070008000000000000077";
    let sec_name = "gatehouse-sec-01960000000070008000000000000077";
    seed_owned(
        &cluster,
        pod_name,
        "uid-77",
        Some((sec_name, "sec-uid-77")),
        "Running",
        None,
    )
    .await;
    let untracked_id =
        RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{pod_name}")).unwrap();
    backend.destroy(&untracked_id).await.unwrap();
    assert!(cluster.pods.lock().await.is_empty());
    assert!(cluster.secrets.lock().await.is_empty());
    server.abort();
}

#[tokio::test]
async fn signals_send_uid_preconditioned_delete_and_reject_unsupported() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let process = backend.spawn(valid_launch_spec()).await.unwrap();
    assert!(matches!(
        process.signal(ProcessSignal::Suspend).await,
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        process.signal(ProcessSignal::Resume).await,
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        process.signal(ProcessSignal::Interrupt).await,
        Err(RuntimeError::Unsupported(_))
    ));

    let PersistedRuntimeIdentity::KubernetesPod {
        pod_name, pod_uid, ..
    } = process.persisted_identity()
    else {
        panic!("expected KubernetesPod");
    };
    cluster
        .pods
        .lock()
        .await
        .get_mut(&pod_name)
        .unwrap()
        .delete_polls_remaining = 5;

    process.signal(ProcessSignal::Terminate).await.unwrap();
    process.signal(ProcessSignal::Kill).await.unwrap();
    let deletes = cluster.delete_requests.lock().await;
    assert_eq!(deletes.len(), 2);
    assert_eq!(deletes[0].2["gracePeriodSeconds"], json!(30));
    assert_eq!(deletes[0].2["preconditions"]["uid"], json!(pod_uid));
    assert_eq!(deletes[1].2["gracePeriodSeconds"], json!(0));
    assert_eq!(deletes[1].2["preconditions"]["uid"], json!(pod_uid));
    server.abort();
}

#[tokio::test]
async fn destroy_waits_for_pod_removal_and_refuses_foreign_pods() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let pod_name = "gatehouse-01960000000070008000000000000099";
    cluster.pods.lock().await.insert(
        pod_name.into(),
        StoredPod {
            uid: "uid-terminating".into(),
            manifest: json!({
                "metadata": {
                    "name": pod_name,
                    "labels": {
                        MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                        RUNTIME_LABEL: RUNTIME_VALUE,
                        INSTANCE_LABEL: "inst-1",
                    }
                }
            }),
            phase: "Running".into(),
            exit_code: None,
            signal: None,
            delete_polls_remaining: 2,
        },
    );
    let pid = RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{pod_name}")).unwrap();
    backend.destroy(&pid).await.unwrap();
    assert!(cluster.pods.lock().await.is_empty());

    let foreign_name = "gatehouse-01960000000070008000000000000098";
    cluster.pods.lock().await.insert(
        foreign_name.into(),
        StoredPod {
            uid: "uid-foreign".into(),
            manifest: json!({
                "metadata": { "name": foreign_name, "labels": { "app": "other" } }
            }),
            phase: "Running".into(),
            exit_code: None,
            signal: None,
            delete_polls_remaining: 0,
        },
    );
    let foreign_pid =
        RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{foreign_name}")).unwrap();
    assert!(backend.destroy(&foreign_pid).await.is_err());
    assert!(cluster.pods.lock().await.contains_key(foreign_name));
    server.abort();
}

fn pod_identity(
    pod_name: &str,
    pod_uid: &str,
    secret_name: Option<&str>,
) -> PersistedRuntimeIdentity {
    PersistedRuntimeIdentity::KubernetesPod {
        namespace: "gatehouse-sessions".into(),
        pod_name: pod_name.into(),
        pod_uid: pod_uid.into(),
        secret_name: secret_name.map(str::to_owned),
        network_policy_name: None,
        workspace_secret_name: None,
    }
}

#[tokio::test]
async fn reconcile_runtime_checks_ownership_uid_and_unknown_phases() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    // Running orphan + Unknown-phase orphan both reap cleanly.
    let pod1 = "gatehouse-01960000000070008000000000000001";
    let sec1 = "gatehouse-sec-01960000000070008000000000000001";
    seed_owned(
        &cluster,
        pod1,
        "uid-1",
        Some((sec1, "sec-uid-1")),
        "Unknown",
        None,
    )
    .await;
    let id1 = RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{pod1}")).unwrap();
    assert_eq!(
        backend.inspect(&id1).await.unwrap(),
        ProcessInspection::Running
    );
    assert_eq!(
        backend
            .reconcile_runtime(&id1, &pod_identity(pod1, "uid-1", Some(sec1)))
            .await
            .unwrap(),
        RuntimeReconcileOutcome::Terminated
    );
    assert!(!cluster.pods.lock().await.contains_key(pod1));
    assert!(!cluster.secrets.lock().await.contains_key(sec1));

    let pod2 = "gatehouse-01960000000070008000000000000002";
    let sec2 = "gatehouse-sec-01960000000070008000000000000002";
    seed_owned(
        &cluster,
        pod2,
        "uid-2",
        Some((sec2, "sec-uid-2")),
        "Succeeded",
        Some(0),
    )
    .await;
    let id2 = RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{pod2}")).unwrap();
    assert_eq!(
        backend
            .reconcile_runtime(&id2, &pod_identity(pod2, "uid-2", Some(sec2)))
            .await
            .unwrap(),
        RuntimeReconcileOutcome::AlreadyExited
    );

    // Recycled pod name (UID mismatch) must never be deleted.
    let pod3 = "gatehouse-01960000000070008000000000000003";
    seed_owned(&cluster, pod3, "uid-recycled-new", None, "Running", None).await;
    let deletes_before = cluster.delete_requests.lock().await.len();
    let id3 = RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{pod3}")).unwrap();
    assert_eq!(
        backend
            .reconcile_runtime(&id3, &pod_identity(pod3, "uid-old-stale", None))
            .await
            .unwrap(),
        RuntimeReconcileOutcome::SkippedUnverified
    );
    assert_eq!(cluster.delete_requests.lock().await.len(), deletes_before);

    // Missing pod with lingering owned secret still cleans up the secret.
    let pod4 = "gatehouse-01960000000070008000000000000004";
    let sec4 = "gatehouse-sec-01960000000070008000000000000004";
    seed_owned_secret(&cluster, pod4, sec4, "sec-uid-4").await;
    let id4 = RuntimeProcessId::parse(format!("k8s:gatehouse-sessions/{pod4}")).unwrap();
    assert_eq!(
        backend
            .reconcile_runtime(&id4, &pod_identity(pod4, "uid-4", Some(sec4)))
            .await
            .unwrap(),
        RuntimeReconcileOutcome::AlreadyExited
    );
    assert!(!cluster.secrets.lock().await.contains_key(sec4));

    assert!(
        backend
            .reconcile_runtime(&id1, &pod_identity(pod4, "uid-4", None))
            .await
            .is_err()
    );
    server.abort();
}

async fn seed_owned(
    cluster: &MockCluster,
    pod_name: &str,
    pod_uid: &str,
    secret: Option<(&str, &str)>,
    phase: &str,
    exit_code: Option<i32>,
) {
    cluster.pods.lock().await.insert(
        pod_name.into(),
        StoredPod {
            uid: pod_uid.into(),
            manifest: json!({
                "metadata": {
                    "name": pod_name,
                    "labels": {
                        MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                        RUNTIME_LABEL: RUNTIME_VALUE,
                        INSTANCE_LABEL: "orphan-inst",
                    }
                }
            }),
            phase: phase.into(),
            exit_code,
            signal: None,
            delete_polls_remaining: 0,
        },
    );
    if let Some((sec_name, sec_uid)) = secret {
        seed_owned_secret(cluster, pod_name, sec_name, sec_uid).await;
    }
}

async fn seed_owned_secret(cluster: &MockCluster, pod_name: &str, sec_name: &str, sec_uid: &str) {
    cluster.secrets.lock().await.insert(
        sec_name.into(),
        StoredSecret {
            uid: sec_uid.into(),
            manifest: json!({
                "metadata": {
                    "name": sec_name,
                    "labels": {
                        MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                        RUNTIME_LABEL: RUNTIME_VALUE,
                        POD_LABEL: pod_name,
                    }
                }
            }),
        },
    );
}

#[derive(Clone, Copy)]
enum WsTestMode {
    V5FragmentedAndStderrFlood,
    V4AndChannelError,
}

#[tokio::test]
async fn websocket_attach_handles_fragments_interleaved_ping_stderr_flood_and_v5_close() {
    let dir = tempfile::TempDir::new().unwrap();
    let pongs = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicUsize::new(0));
    let (addr, server) = spawn_mock_ws_server(
        "127.0.0.1:0",
        WsTestMode::V5FragmentedAndStderrFlood,
        Arc::clone(&pongs),
        Arc::clone(&closed),
    )
    .await
    .unwrap();

    let backend =
        KubernetesBackend::new_insecure_for_test(base_config(format!("http://{addr}"), dir.path()))
            .unwrap();
    let process = backend.spawn(valid_launch_spec()).await.unwrap();

    // Server sends 80 stderr frames (>64 capacity) + fragmented stdout with interleaved Ping.
    // Reading stdout FIRST must not deadlock on unread stderr.
    let reassembled = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(reassembled.as_ref(), b"frag-1:frag-2");

    // Verify client stdin -> server echo -> stdout works too.
    process.write_stdin(b"hello-k8s\n").await.unwrap();
    let echoed = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(echoed.as_ref(), b"hello-k8s\n");

    // Verify bounded stderr ring retained recent chunks without stalling stdout or Ping/Pong.
    let stderr_chunk = process.read_stderr().await.unwrap().unwrap();
    assert!(stderr_chunk.starts_with(b"stderr-"));

    process.close_stdin().await.unwrap();
    assert!(matches!(
        process.write_stdin(b"after-close").await,
        Err(RuntimeError::ProcessUnavailable(_))
    ));
    assert_eq!(process.read_stdout().await.unwrap(), None);
    assert_eq!(pongs.load(Ordering::SeqCst), 1);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn websocket_v4_rejects_close_stdin_and_surfaces_channel_3_errors() {
    let dir = tempfile::TempDir::new().unwrap();
    let pongs = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicUsize::new(0));
    let (addr, server) =
        spawn_mock_ws_server("127.0.0.1:0", WsTestMode::V4AndChannelError, pongs, closed)
            .await
            .unwrap();

    let backend =
        KubernetesBackend::new_insecure_for_test(base_config(format!("http://{addr}"), dir.path()))
            .unwrap();
    let process = backend.spawn(valid_launch_spec()).await.unwrap();
    assert!(matches!(
        process.close_stdin().await,
        Err(RuntimeError::Unsupported(_))
    ));
    let err = process.read_stdout().await.unwrap_err();
    assert!(err.to_string().contains("container failed"));
    drop(process);
    server.abort();
}

#[tokio::test]
async fn ipv6_api_url_and_websocket_attach_work_end_to_end() {
    let dir = tempfile::TempDir::new().unwrap();
    let pongs = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicUsize::new(0));
    let Ok((addr, server)) = spawn_mock_ws_server(
        "[::1]:0",
        WsTestMode::V5FragmentedAndStderrFlood,
        pongs,
        closed,
    )
    .await
    else {
        // Host sandbox has no IPv6 loopback interface configured.
        return;
    };
    let backend =
        KubernetesBackend::new_insecure_for_test(base_config(format!("http://{addr}"), dir.path()))
            .unwrap();
    let process = backend.spawn(valid_launch_spec()).await.unwrap();
    let out = process.read_stdout().await.unwrap().unwrap();
    assert_eq!(out.as_ref(), b"frag-1:frag-2");
    process.close_stdin().await.unwrap();
    server.abort();
}

async fn spawn_mock_ws_server(
    bind_addr: &str,
    mode: WsTestMode,
    pongs: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
) -> std::io::Result<(std::net::SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let mut pod_name = String::new();
        while let Ok((mut stream, _)) = listener.accept().await {
            let Some((head, body)) = read_full_http_request(&mut stream).await else {
                continue;
            };
            if head.starts_with("POST /api/v1/namespaces/gatehouse-sessions/pods ") {
                let parsed: Value = serde_json::from_slice(&body).unwrap_or_default();
                pod_name = parsed["metadata"]["name"]
                    .as_str()
                    .unwrap_or("gatehouse-ws")
                    .to_owned();
                let resp = json!({
                    "metadata": {
                        "name": pod_name,
                        "uid": "ws-pod-uid",
                        "labels": parsed["metadata"]["labels"],
                    },
                    "status": { "phase": "Running" }
                })
                .to_string();
                let _ = write_http_json(&mut stream, "201 Created", &resp).await;
            } else if head.starts_with("GET /api/v1/namespaces/gatehouse-sessions/pods/")
                && head.contains("/attach?")
            {
                let pongs = Arc::clone(&pongs);
                let closed = Arc::clone(&closed);
                tokio::spawn(async move {
                    serve_ws_attach(stream, &head, mode, pongs, closed).await;
                });
            } else if head.starts_with("GET /api/v1/namespaces/gatehouse-sessions/pods/") {
                let resp = json!({
                    "metadata": {
                        "name": pod_name,
                        "uid": "ws-pod-uid",
                        "labels": {
                            MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                            RUNTIME_LABEL: RUNTIME_VALUE,
                        }
                    },
                    "status": { "phase": "Running" }
                })
                .to_string();
                let _ = write_http_json(&mut stream, "200 OK", &resp).await;
            }
        }
    });
    Ok((addr, server))
}

async fn read_full_http_request(stream: &mut tokio::net::TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let mut body = buf.split_off(header_end);
    while body.len() < content_len {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    Some((head, body))
}

async fn write_http_json(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn serve_ws_attach(
    mut stream: tokio::net::TcpStream,
    head: &str,
    mode: WsTestMode,
    pongs: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
) {
    let key = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("sec-websocket-key")
                .then(|| v.trim().to_owned())
        })
        .unwrap();
    let mut combined = Vec::new();
    combined.extend_from_slice(key.as_bytes());
    combined.extend_from_slice(WS_GUID.as_bytes());
    let accept = STANDARD.encode(digest(&SHA1_FOR_LEGACY_USE_ONLY, &combined).as_ref());
    let proto = match mode {
        WsTestMode::V5FragmentedAndStderrFlood => "v5.channel.k8s.io",
        WsTestMode::V4AndChannelError => "v4.channel.k8s.io",
    };
    let upgrade = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\
         Sec-WebSocket-Protocol: {proto}\r\n\r\n"
    );
    let _ = stream.write_all(upgrade.as_bytes()).await;

    match mode {
        WsTestMode::V4AndChannelError => {
            let err_json = r#"{"status":"Failure","message":"container failed"}"#;
            let mut payload = vec![3u8];
            payload.extend_from_slice(err_json.as_bytes());
            let _ = send_server_frame(&mut stream, 0x82, &payload).await;
            let _ = stream.write_all(&[0x88, 0x00]).await;
        }
        WsTestMode::V5FragmentedAndStderrFlood => {
            for index in 0..80 {
                let mut msg = vec![2u8];
                msg.extend_from_slice(format!("stderr-{index}\n").as_bytes());
                let _ = send_server_frame(&mut stream, 0x82, &msg).await;
            }
            // Fragmented stdout message with an interleaved Ping frame per RFC 6455 §5.4.
            let _ = send_server_frame(&mut stream, 0x02, b"\x01frag-1:").await;
            let _ = send_server_frame(&mut stream, 0x89, b"ping-1").await;
            let _ = send_server_frame(&mut stream, 0x80, b"frag-2").await;
            while let Some((opcode, payload)) = read_masked_frame(&mut stream).await {
                if opcode == 0xa && payload == b"ping-1" {
                    pongs.fetch_add(1, Ordering::SeqCst);
                } else if opcode == 0x2 && payload.first() == Some(&0) {
                    let mut out = vec![1u8];
                    out.extend_from_slice(&payload[1..]);
                    let _ = send_server_frame(&mut stream, 0x82, &out).await;
                } else if opcode == 0x2 && payload == [255, 0] {
                    closed.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(&[0x88, 0x00]).await;
                    break;
                }
            }
        }
    }
}

async fn send_server_frame(
    stream: &mut tokio::net::TcpStream,
    first_byte: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    let mut frame = vec![first_byte];
    if payload.len() <= 125 {
        frame.push(u8::try_from(payload.len()).unwrap());
    } else {
        frame.push(126);
        frame.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame).await?;
    stream.flush().await
}

async fn read_masked_frame(stream: &mut tokio::net::TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).await.ok()?;
    let opcode = head[0] & 0x0f;
    let len = match head[1] & 0x7f {
        126 => {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).await.ok()?;
            usize::from(u16::from_be_bytes(ext))
        }
        127 => {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext).await.ok()?;
            usize::try_from(u64::from_be_bytes(ext)).ok()?
        }
        small => usize::from(small),
    };
    let mut mask = [0u8; 4];
    stream.read_exact(&mut mask).await.ok()?;
    let mut data = vec![0u8; len];
    stream.read_exact(&mut data).await.ok()?;
    for (i, byte) in data.iter_mut().enumerate() {
        *byte ^= mask[i % 4];
    }
    Some((opcode, data))
}

#[tokio::test]
async fn mcp_ca_pem_is_staged_in_immutable_secret_and_mounted_read_only() {
    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;
    let mut cfg = base_config(base, dir.path());
    cfg.is_exec_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();

    let mut spec = valid_launch_spec();
    let pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    spec.mcp_ca_pem = Some(pem.into());
    spec.environment
        .insert_plain("MOCHIBA_MCP_CA_FILE", "/var/run/mochiba/mcp-ca.pem")
        .unwrap();
    let process = backend.spawn(spec).await.unwrap();
    let PersistedRuntimeIdentity::KubernetesPod {
        pod_name,
        secret_name: Some(secret_name),
        ..
    } = process.persisted_identity()
    else {
        panic!("expected pod and secret");
    };
    {
        let secrets = cluster.secrets.lock().await;
        let stored_secret = secrets.get(&secret_name).unwrap();
        assert_eq!(stored_secret.manifest["immutable"], json!(true));
        assert_eq!(
            stored_secret.manifest["stringData"]["mcp_ca.pem"],
            json!(pem)
        );
    }
    {
        let pods = cluster.pods.lock().await;
        let pod = pods.get(&pod_name).unwrap();
        let mounts = pod.manifest["spec"]["containers"][0]["volumeMounts"]
            .as_array()
            .unwrap();
        let ca_mount = mounts.iter().find(|m| m["name"] == "mochiba-ca").unwrap();
        assert_eq!(ca_mount["mountPath"], json!("/var/run/mochiba"));
        assert_eq!(ca_mount["readOnly"], json!(true));
        let volumes = pod.manifest["spec"]["volumes"].as_array().unwrap();
        let ca_vol = volumes.iter().find(|v| v["name"] == "mochiba-ca").unwrap();
        assert_eq!(ca_vol["secret"]["items"][0]["key"], json!("mcp_ca.pem"));
        assert_eq!(ca_vol["secret"]["items"][0]["path"], json!("mcp-ca.pem"));
    }
    backend.destroy(process.id()).await.unwrap();
    server.abort();
}

async fn list_np_handler(
    State(cluster): State<MockCluster>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    cluster
        .lifecycle_log
        .lock()
        .await
        .push("probe:np:list".into());
    Ok((StatusCode::OK, Json(json!({ "items": [] }))))
}

async fn create_np_handler(
    State(cluster): State<MockCluster>,
    axum::extract::Query(query): axum::extract::Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    if query.get("dryRun").map(String::as_str) == Some("All") {
        cluster
            .lifecycle_log
            .lock()
            .await
            .push("probe:np:dry_run".into());
        if *cluster.deny_network_policy_dry_run.lock().await {
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok((
            StatusCode::CREATED,
            Json(json!({
                "metadata": { "name": body["metadata"]["name"], "uid": "dry-run-uid" }
            })),
        ));
    }
    let name = body["metadata"]["name"]
        .as_str()
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_owned();
    let uid = format!(
        "np-uid-{}",
        cluster.next_uid.fetch_add(1, Ordering::SeqCst) + 1
    );
    cluster
        .lifecycle_log
        .lock()
        .await
        .push(format!("create:np:{name}"));
    cluster.network_policies.lock().await.insert(
        name.clone(),
        StoredSecret {
            uid: uid.clone(),
            manifest: body.clone(),
        },
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "metadata": {
                "name": name,
                "uid": uid,
                "labels": body["metadata"]["labels"],
            }
        })),
    ))
}

async fn get_np_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    check_auth(&cluster, &headers).await?;
    let guard = cluster.network_policies.lock().await;
    let Some(np) = guard.get(&name) else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok((
        StatusCode::OK,
        Json(json!({
            "metadata": {
                "name": name,
                "uid": np.uid,
                "labels": np.manifest["metadata"]["labels"],
            }
        })),
    ))
}

async fn delete_np_handler(
    State(cluster): State<MockCluster>,
    AxumPath((_ns, name)): AxumPath<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<StatusCode, StatusCode> {
    check_auth(&cluster, &headers).await?;
    cluster
        .lifecycle_log
        .lock()
        .await
        .push(format!("delete:np:{name}"));
    let mut guard = cluster.network_policies.lock().await;
    let Some(np) = guard.get(&name) else {
        return Err(StatusCode::NOT_FOUND);
    };
    if body["preconditions"]["uid"].as_str() != Some(np.uid.as_str()) {
        return Err(StatusCode::CONFLICT);
    }
    guard.remove(&name);
    Ok(StatusCode::OK)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn network_policy_verifies_rbac_orders_lifecycle_and_unifies_ca_secret() {
    use orch_runtime::{NetworkIsolationSpec, StagedWorkspaceInput};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let dir = tempfile::TempDir::new().unwrap();
    let cluster = MockCluster::new("token-v1");
    let (base, server) = cluster.spawn_server().await;

    // 1. Dry-run RBAC denial must fail verification closed.
    *cluster.deny_network_policy_dry_run.lock().await = true;
    let mut cfg = base_config(base.clone(), dir.path());
    cfg.is_network_policy_enforcement_enabled = true;
    let denied_backend = KubernetesBackend::new_insecure_for_test(cfg.clone()).unwrap();
    assert!(!denied_backend.verify_network_isolation().await.unwrap());
    assert!(
        !denied_backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    // 2. Passing both list and dry-run create enables NetworkIsolation.
    *cluster.deny_network_policy_dry_run.lock().await = false;
    let backend = KubernetesBackend::new_insecure_for_test(cfg).unwrap();
    assert!(backend.verify_network_isolation().await.unwrap());
    assert!(
        backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    // 3. Spawn with Policy + both MCP & proxy CA + verified Git bundle Secret.
    let bundle_path = dir.path().join("repo.bundle");
    let bundle_bytes = b"fake-git-bundle-bytes";
    std::fs::write(&bundle_path, bundle_bytes).unwrap();
    let bundle_sha256: String = ring::digest::digest(&ring::digest::SHA256, bundle_bytes)
        .as_ref()
        .iter()
        .fold(String::with_capacity(64), |mut acc, byte| {
            use std::fmt::Write as _;
            let _ = write!(&mut acc, "{byte:02x}");
            acc
        });
    let pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    let mut spec = valid_launch_spec();
    spec.network = NetworkPolicy::Policy;
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "sess-k8s".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)), 8080),
        dns_servers: vec![],
        is_cluster_dns_allowed: true,
        extra_allowed_tcp: vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9)),
            8443,
        )],
    });
    spec.mcp_ca_pem = Some(pem.into());
    spec.proxy_ca_pem = Some(pem.into());
    spec.staged_workspace = Some(StagedWorkspaceInput::Bundle {
        path: bundle_path.clone(),
        sha256: bundle_sha256,
        commit: "b".repeat(40),
        canonical_url: "https://git.example.test/org/repo.git".into(),
    });

    let process = backend.spawn(spec).await.unwrap();
    let PersistedRuntimeIdentity::KubernetesPod {
        pod_name,
        network_policy_name: Some(np_name),
        workspace_secret_name: Some(ws_name),
        ..
    } = process.persisted_identity()
    else {
        panic!("expected pod with NetworkPolicy and workspace secret");
    };

    // Unified CA volume must mount /var/run/mochiba exactly once with both items.
    {
        let pods = cluster.pods.lock().await;
        let pod = pods.get(&pod_name).unwrap();
        let mounts = pod.manifest["spec"]["containers"][0]["volumeMounts"]
            .as_array()
            .unwrap();
        assert_eq!(
            mounts
                .iter()
                .filter(|m| m["mountPath"] == json!("/var/run/mochiba"))
                .count(),
            1
        );
        let init_containers = pod.manifest["spec"]["initContainers"].as_array().unwrap();
        assert!(
            init_containers
                .iter()
                .any(|c| c["name"] == "stage-workspace")
        );
        assert!(cluster.secrets.lock().await.contains_key(&ws_name));
    }

    // NetworkPolicy must be created BEFORE Pod, and deleted AFTER Pod.
    backend.destroy(process.id()).await.unwrap();
    let log = cluster.lifecycle_log.lock().await.clone();
    let create_np_idx = log
        .iter()
        .position(|e| e == &format!("create:np:{np_name}"))
        .unwrap();
    let create_pod_idx = log
        .iter()
        .position(|e| e == &format!("create:pod:{pod_name}"))
        .unwrap();
    let delete_pod_idx = log
        .iter()
        .position(|e| e == &format!("delete:pod:{pod_name}"))
        .unwrap();
    let delete_np_idx = log
        .iter()
        .position(|e| e == &format!("delete:np:{np_name}"))
        .unwrap();
    assert!(create_np_idx < create_pod_idx);
    assert!(delete_pod_idx < delete_np_idx);
    assert!(cluster.network_policies.lock().await.is_empty());
    assert!(cluster.secrets.lock().await.is_empty());

    // 4. Oversized, digest-mismatched, and host-directory workspaces all fail closed.
    let big_bundle = dir.path().join("big.bundle");
    std::fs::write(&big_bundle, vec![0u8; 800_000]).unwrap();
    let mut big_spec = valid_launch_spec();
    big_spec.staged_workspace = Some(StagedWorkspaceInput::Bundle {
        path: big_bundle,
        sha256: "a".repeat(64),
        commit: "b".repeat(40),
        canonical_url: "https://git.example.test/org/repo.git".into(),
    });
    assert!(backend.spawn(big_spec).await.is_err());

    let mut bad_digest = valid_launch_spec();
    bad_digest.staged_workspace = Some(StagedWorkspaceInput::Bundle {
        path: bundle_path,
        sha256: "0".repeat(64),
        commit: "b".repeat(40),
        canonical_url: "https://git.example.test/org/repo.git".into(),
    });
    assert!(backend.spawn(bad_digest).await.is_err());

    let mut dir_spec = valid_launch_spec();
    dir_spec.staged_workspace = Some(StagedWorkspaceInput::Directory {
        host_path: dir.path().to_path_buf(),
    });
    assert!(matches!(
        backend.ensure_supported(&dir_spec),
        Err(RuntimeError::Unsupported(_))
    ));

    // 5. Enforcer remove() rejects non-gatehouse or invalid DNS label handle IDs.
    let err = orch_network::NetworkEnforcer::remove(&backend.enforcer, "../other")
        .await
        .expect_err("invalid handle_id must be rejected");
    assert!(err.to_string().contains("network_policy_name"));

    server.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn exec_pty_and_portforward_websockets_round_trip_loopback() {
    use crate::process::{KubernetesPtySession, PortForwardManager};
    use crate::ws::{
        AttachAttempt, CHANNEL_RESIZE, CHANNEL_STDIN, CHANNEL_STDOUT, connect_exec_pty,
    };
    use base64::Engine as _;
    use orch_runtime::{ProcessSignal, PtySession as _};
    use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut req_buf = vec![0u8; 4096];
                let n = stream.read(&mut req_buf).await.unwrap();
                let req = String::from_utf8_lossy(&req_buf[..n]).into_owned();
                let key = req
                    .lines()
                    .find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))
                    .unwrap()
                    .trim();
                let accept = base64::engine::general_purpose::STANDARD.encode(
                    digest(
                        &SHA1_FOR_LEGACY_USE_ONLY,
                        format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
                    )
                    .as_ref(),
                );
                let proto = if req.contains("/portforward") {
                    "v4.channel.k8s.io"
                } else {
                    "v5.channel.k8s.io"
                };
                let resp = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: {proto}\r\n\r\n"
                );
                stream.write_all(resp.as_bytes()).await.unwrap();

                if req.contains("/exec") {
                    // Expect initial CHANNEL_RESIZE frame, then echo STDIN -> STDOUT.
                    let (_, resize_frame) = read_masked_frame(&mut stream).await.unwrap();
                    assert_eq!(resize_frame[0], CHANNEL_RESIZE);
                    let (_, stdin_frame) = read_masked_frame(&mut stream).await.unwrap();
                    assert_eq!(stdin_frame[0], CHANNEL_STDIN);
                    let mut reply = vec![CHANNEL_STDOUT];
                    reply.extend_from_slice(&stdin_frame[1..]);
                    send_server_frame(&mut stream, 0x82, &reply).await.unwrap();
                    let (_, sig_frame) = read_masked_frame(&mut stream).await.unwrap();
                    assert_eq!(sig_frame, vec![CHANNEL_STDIN, 0x03]);
                    send_server_frame(&mut stream, 0x88, &[]).await.unwrap();
                } else if req.contains("/portforward") {
                    // Send 2-byte LE port header on channel 0 + 1, then echo HTTP response.
                    let port: u16 = 4096;
                    let mut h0 = vec![0u8];
                    h0.extend_from_slice(&port.to_le_bytes());
                    send_server_frame(&mut stream, 0x82, &h0).await.unwrap();
                    let mut h1 = vec![1u8];
                    h1.extend_from_slice(&port.to_le_bytes());
                    send_server_frame(&mut stream, 0x82, &h1).await.unwrap();
                    let (_, data) = read_masked_frame(&mut stream).await.unwrap();
                    assert_eq!(data[0], 0);
                    let mut reply = vec![0u8];
                    reply.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                    send_server_frame(&mut stream, 0x82, &reply).await.unwrap();
                    send_server_frame(&mut stream, 0x88, &[]).await.unwrap();
                }
            });
        }
    });

    // Test exec PTY WebSocket session.
    let api_url = url::Url::parse(&format!("http://{addr}")).unwrap();
    let AttachAttempt::Connected(conn) = connect_exec_pty(
        &api_url,
        None,
        "gatehouse-sessions",
        "gatehouse-pod1",
        &["/bin/sh".into(), "-i".into()],
        "token-v1",
    )
    .await
    .unwrap() else {
        panic!("expected exec connection");
    };
    let pty = KubernetesPtySession::start(conn, 100, 30).await.unwrap();
    pty.write(b"hi\n").await.unwrap();
    assert_eq!(pty.read().await.unwrap().unwrap().as_ref(), b"hi\n");
    pty.signal(ProcessSignal::Interrupt).await.unwrap();
    pty.close().await.unwrap();

    // Test portforward loopback bridge.
    let dir = tempfile::TempDir::new().unwrap();
    let token_file = dir.path().join("token");
    std::fs::write(&token_file, "token-v1\n").unwrap();
    let client = crate::client::K8sClient::new_insecure_for_test(
        api_url,
        "gatehouse-sessions".into(),
        token_file,
    )
    .unwrap();
    let pf = PortForwardManager::start(
        client,
        "gatehouse-pod1".into(),
        &[PublishedPort {
            name: "opencode-http".into(),
            container_port: 4096,
        }],
    )
    .await
    .unwrap();
    assert!(pf.endpoints[0].address.ip().is_loopback());
    // Verify TCP client write half-close still receives full pod response.
    let mut tcp = tokio::net::TcpStream::connect(pf.endpoints[0].address)
        .await
        .unwrap();
    tcp.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    tcp.shutdown().await.unwrap();
    let mut resp = Vec::new();
    tcp.read_to_end(&mut resp).await.unwrap();
    assert!(String::from_utf8_lossy(&resp).contains("200 OK"));
    pf.abort();
    server.abort();
}
