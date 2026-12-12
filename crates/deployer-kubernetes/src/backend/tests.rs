use super::namespace::{LIST_PAGE_LIMIT, Namespace};
use crate::{KubernetesConfig, manifests};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use deployer::{Bootstrap, DeployError};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use uuid::Uuid;

fn base_config_json() -> Value {
    json!({
        "api": "https://kubernetes.example",
        "namespace": "mochiba-workers",
        "token_file": "/var/run/secrets/kubernetes.io/serviceaccount/token",
        "ca_file": "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt",
        "image": format!("registry.example/worker@sha256:{}", "a".repeat(64)),
        "cpu_millis": 1000,
        "memory_mib": 2048
    })
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gateway.example".into(),
        server_ca: "fixture-ca".into(),
        token: "fixture-secret-token".into(),
        orchestrator_config: "[orchestrator]\nbackend = \"kubernetes\"\n".into(),
    }
}

#[test]
fn defaults_disable_service_account_automount_and_omit_optional_fields() {
    let config: KubernetesConfig = serde_json::from_value(base_config_json()).unwrap();
    config.validate().unwrap();

    let id = Uuid::now_v7();
    let bootstrap = sample_bootstrap();
    let secret = manifests::secret(id, &bootstrap);
    let pod = manifests::pod(&config, id, &bootstrap);

    assert_eq!(
        secret["metadata"]["labels"][manifests::LEASE],
        id.to_string()
    );
    assert_eq!(
        secret["metadata"]["labels"][manifests::MANAGED_BY],
        manifests::MANAGED_BY_VALUE
    );
    assert_eq!(pod["metadata"]["labels"][manifests::LEASE], id.to_string());
    assert_eq!(
        pod["metadata"]["labels"][manifests::MANAGED_BY],
        manifests::MANAGED_BY_VALUE
    );

    let spec = pod["spec"].as_object().unwrap();
    assert_eq!(spec["automountServiceAccountToken"], false);
    assert!(!spec.contains_key("serviceAccountName"));
    assert!(!spec.contains_key("runtimeClassName"));
    assert!(!spec.contains_key("imagePullSecrets"));
    assert!(
        spec["containers"][0]["resources"]["limits"]
            .get("ephemeral-storage")
            .is_none()
    );
}

#[test]
fn explicit_pod_options_validate_and_render_in_manifest() {
    let mut raw = base_config_json();
    raw["service_account"] = json!("worker-orchestrator.sa");
    raw["automount_service_account_token"] = json!(true);
    raw["runtime_class_name"] = json!("kata-fc");
    raw["image_pull_secrets"] = json!(["regcred-primary", "regcred.backup"]);
    raw["ephemeral_storage_mib"] = json!(4096);

    let config: KubernetesConfig = serde_json::from_value(raw).unwrap();
    config.validate().unwrap();

    let id = Uuid::now_v7();
    let pod = manifests::pod(&config, id, &sample_bootstrap());
    let spec = pod["spec"].as_object().unwrap();
    assert_eq!(spec["automountServiceAccountToken"], true);
    assert_eq!(spec["serviceAccountName"], "worker-orchestrator.sa");
    assert_eq!(spec["runtimeClassName"], "kata-fc");
    assert_eq!(
        spec["imagePullSecrets"],
        json!([{"name": "regcred-primary"}, {"name": "regcred.backup"}])
    );
    assert_eq!(
        spec["containers"][0]["resources"]["requests"]["ephemeral-storage"],
        "4096Mi"
    );
    assert_eq!(
        spec["containers"][0]["resources"]["limits"]["ephemeral-storage"],
        "4096Mi"
    );
    assert_eq!(
        spec["initContainers"][0]["resources"]["limits"]["ephemeral-storage"],
        "4096Mi"
    );
}

#[test]
fn config_rejects_automount_without_service_account_and_invalid_optional_fields() {
    let mut automount_without_sa = base_config_json();
    automount_without_sa["automount_service_account_token"] = json!(true);
    let cfg: KubernetesConfig = serde_json::from_value(automount_without_sa).unwrap();
    assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));

    let mut bad_sa = base_config_json();
    bad_sa["service_account"] = json!("Invalid_Upper");
    let cfg: KubernetesConfig = serde_json::from_value(bad_sa).unwrap();
    assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));

    let mut bad_runtime = base_config_json();
    bad_runtime["runtime_class_name"] = json!("-leading-dash");
    let cfg: KubernetesConfig = serde_json::from_value(bad_runtime).unwrap();
    assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));

    let mut too_many_pull_secrets = base_config_json();
    too_many_pull_secrets["image_pull_secrets"] =
        json!((0..17).map(|i| format!("pull-{i}")).collect::<Vec<_>>());
    let cfg: KubernetesConfig = serde_json::from_value(too_many_pull_secrets).unwrap();
    assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));

    for bad_ephemeral in [63_u32, 1_048_577] {
        let mut raw = base_config_json();
        raw["ephemeral_storage_mib"] = json!(bad_ephemeral);
        let cfg: KubernetesConfig = serde_json::from_value(raw).unwrap();
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
}

#[tokio::test]
async fn provision_rolls_back_secret_when_pod_creation_fails() {
    #[derive(Clone, Default)]
    struct RollbackStore {
        secrets: Arc<Mutex<HashMap<String, Value>>>,
        delete_uids: Arc<Mutex<Vec<String>>>,
    }

    async fn create_secret(
        State(store): State<RollbackStore>,
        Json(body): Json<Value>,
    ) -> StatusCode {
        let name = body["metadata"]["name"].as_str().unwrap().to_owned();
        let mut stored = body;
        stored["metadata"]["uid"] = json!("secret-uid-1");
        store.secrets.lock().unwrap().insert(name, stored);
        StatusCode::CREATED
    }

    async fn create_pod() -> StatusCode {
        StatusCode::SERVICE_UNAVAILABLE
    }

    async fn get_secret(
        State(store): State<RollbackStore>,
        axum::extract::Path(name): axum::extract::Path<String>,
    ) -> (StatusCode, Json<Value>) {
        if let Some(secret) = store.secrets.lock().unwrap().get(&name).cloned() {
            (StatusCode::OK, Json(secret))
        } else {
            (StatusCode::NOT_FOUND, Json(json!({})))
        }
    }

    async fn delete_secret(
        State(store): State<RollbackStore>,
        axum::extract::Path(name): axum::extract::Path<String>,
        Json(body): Json<Value>,
    ) -> StatusCode {
        let uid = body["preconditions"]["uid"].as_str().unwrap().to_owned();
        store.delete_uids.lock().unwrap().push(uid);
        store.secrets.lock().unwrap().remove(&name);
        StatusCode::OK
    }

    let store = RollbackStore::default();
    let app = Router::new()
        .route("/secrets", post(create_secret))
        .route("/secrets/{name}", get(get_secret).delete(delete_secret))
        .route("/pods", post(create_pod))
        .with_state(store.clone());

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });

    let ns = Namespace {
        client: Client::new(),
        base,
        token: "fixture".into(),
    };
    let config: KubernetesConfig = serde_json::from_value(base_config_json()).unwrap();
    let id = Uuid::now_v7();

    assert!(matches!(
        ns.provision(&config, id, &sample_bootstrap()).await,
        Err(DeployError::Unavailable)
    ));
    assert!(store.secrets.lock().unwrap().is_empty());
    assert_eq!(
        store.delete_uids.lock().unwrap().as_slice(),
        ["secret-uid-1"]
    );
    server.abort();
}

#[derive(Clone)]
struct ListFixture {
    pod_page1: Uuid,
    pod_page2: Uuid,
    secret_only: Uuid,
    wrong_label_id: Uuid,
}

async fn mock_list_pods(
    State(f): State<ListFixture>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let expected_selector = format!(
        "{}={},{}",
        manifests::MANAGED_BY,
        manifests::MANAGED_BY_VALUE,
        manifests::LEASE
    );
    assert_eq!(
        params.get("labelSelector").map(String::as_str),
        Some(expected_selector.as_str())
    );
    assert_eq!(
        params.get("limit").map(String::as_str),
        Some(LIST_PAGE_LIMIT)
    );
    match params.get("continue").map(String::as_str) {
        None => Json(json!({
            "metadata": {"continue": "page-2+token=="},
            "items": [
                {
                    "metadata": {
                        "name": Bootstrap::machine_name(f.pod_page1),
                        "labels": {
                            manifests::LEASE: f.pod_page1.to_string(),
                            manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                        }
                    }
                },
                {
                    "metadata": {
                        "name": "unmanaged-pod",
                        "labels": {
                            manifests::LEASE: f.pod_page1.to_string(),
                            manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                        }
                    }
                },
                {
                    "metadata": {
                        "name": Bootstrap::machine_name(f.wrong_label_id),
                        "labels": {
                            manifests::LEASE: Uuid::nil().to_string(),
                            manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                        }
                    }
                },
                {
                    "metadata": {
                        "name": Bootstrap::machine_name(f.wrong_label_id),
                        "labels": {
                            manifests::LEASE: f.wrong_label_id.to_string()
                        }
                    }
                }
            ]
        })),
        Some("page-2+token==") => Json(json!({
            "metadata": {},
            "items": [
                {
                    "metadata": {
                        "name": Bootstrap::machine_name(f.pod_page2),
                        "labels": {
                            manifests::LEASE: f.pod_page2.to_string(),
                            manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                        }
                    }
                }
            ]
        })),
        other => panic!("unexpected continue token: {other:?}"),
    }
}

async fn mock_list_secrets(
    State(f): State<ListFixture>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let expected_selector = format!(
        "{}={},{}",
        manifests::MANAGED_BY,
        manifests::MANAGED_BY_VALUE,
        manifests::LEASE
    );
    assert_eq!(
        params.get("labelSelector").map(String::as_str),
        Some(expected_selector.as_str())
    );
    assert_eq!(
        params.get("limit").map(String::as_str),
        Some(LIST_PAGE_LIMIT)
    );
    match params.get("continue").map(String::as_str) {
        None => Json(json!({
            "metadata": {"continue": "sec-2"},
            "items": [
                {
                    "metadata": {
                        "name": Bootstrap::machine_name(f.pod_page1),
                        "labels": {
                            manifests::LEASE: f.pod_page1.to_string(),
                            manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                        }
                    }
                }
            ]
        })),
        Some("sec-2") => Json(json!({
            "metadata": {"continue": ""},
            "items": [
                {
                    "metadata": {
                        "name": Bootstrap::machine_name(f.secret_only),
                        "labels": {
                            manifests::LEASE: f.secret_only.to_string(),
                            manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                        }
                    }
                }
            ]
        })),
        other => panic!("unexpected secret continue token: {other:?}"),
    }
}

#[tokio::test]
async fn list_managed_paginates_pods_and_secrets_and_filters_unowned_entries() {
    let pod_page1 = Uuid::now_v7();
    let pod_page2 = Uuid::now_v7();
    let secret_only = Uuid::now_v7();
    let wrong_label_id = Uuid::now_v7();

    let fixture = ListFixture {
        pod_page1,
        pod_page2,
        secret_only,
        wrong_label_id,
    };
    let app = Router::new()
        .route("/pods", get(mock_list_pods))
        .route("/secrets", get(mock_list_secrets))
        .with_state(fixture);

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });

    let ns = Namespace {
        client: Client::new(),
        base,
        token: "fixture".into(),
    };
    let listed = ns.list_managed().await.unwrap();
    let expected: BTreeSet<Uuid> = [pod_page1, pod_page2, secret_only].into_iter().collect();
    assert_eq!(listed.into_iter().collect::<BTreeSet<_>>(), expected);
    server.abort();
}

#[tokio::test]
async fn release_checks_owner_and_waits_for_actual_deletion() {
    #[derive(Clone)]
    struct Fixture {
        counter: Arc<AtomicUsize>,
        id: Uuid,
    }
    async fn read(State(f): State<Fixture>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
        assert_eq!(headers["authorization"], "Bearer fixture");
        let n = f.counter.fetch_add(1, Ordering::SeqCst);
        if n >= 3 {
            return (StatusCode::NOT_FOUND, Json(json!({})));
        }
        let owner = if n == 0 { Uuid::nil() } else { f.id };
        (
            StatusCode::OK,
            Json(json!({
                "metadata": {
                    "uid": "current-uid",
                    "labels": {
                        manifests::LEASE: owner,
                        manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                    }
                }
            })),
        )
    }
    async fn remove(State(f): State<Fixture>, Json(value): Json<Value>) -> StatusCode {
        assert_eq!(value["preconditions"]["uid"], "current-uid");
        f.counter.fetch_add(1, Ordering::SeqCst);
        StatusCode::ACCEPTED
    }
    let id = Uuid::now_v7();
    let state = Fixture {
        counter: Arc::default(),
        id,
    };
    let app = Router::new()
        .route(
            &format!("/pods/{}", Bootstrap::machine_name(id)),
            get(read).delete(remove),
        )
        .with_state(state.clone());
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });
    let ns = Namespace {
        client: Client::new(),
        base,
        token: "fixture".into(),
    };
    assert!(matches!(
        ns.remove("pods", id).await,
        Err(DeployError::Conflict)
    ));
    assert!(matches!(
        ns.remove("pods", id).await,
        Err(DeployError::Unavailable)
    ));
    ns.remove("pods", id).await.unwrap();
    assert_eq!(state.counter.load(Ordering::SeqCst), 4);
    server.abort();
}

#[derive(Clone, Default)]
struct DestroyFixture {
    pod_present: Arc<Mutex<bool>>,
    secret_present: Arc<Mutex<bool>>,
    pod_deletes: Arc<AtomicUsize>,
    secret_deletes: Arc<AtomicUsize>,
    id: Uuid,
    include_managed_by: bool,
}

async fn mock_destroy_get_pod(State(f): State<DestroyFixture>) -> (StatusCode, Json<Value>) {
    if !*f.pod_present.lock().unwrap() {
        return (StatusCode::NOT_FOUND, Json(json!({})));
    }
    let mut labels = serde_json::Map::new();
    labels.insert(manifests::LEASE.into(), json!(f.id.to_string()));
    if f.include_managed_by {
        labels.insert(
            manifests::MANAGED_BY.into(),
            json!(manifests::MANAGED_BY_VALUE),
        );
    }
    (
        StatusCode::OK,
        Json(json!({"metadata": {"uid": "pod-uid", "labels": labels}})),
    )
}

async fn mock_destroy_delete_pod(State(f): State<DestroyFixture>) -> StatusCode {
    f.pod_deletes.fetch_add(1, Ordering::SeqCst);
    *f.pod_present.lock().unwrap() = false;
    StatusCode::OK
}

async fn mock_destroy_get_secret(State(f): State<DestroyFixture>) -> (StatusCode, Json<Value>) {
    if !*f.secret_present.lock().unwrap() {
        return (StatusCode::NOT_FOUND, Json(json!({})));
    }
    (
        StatusCode::OK,
        Json(json!({
            "metadata": {
                "uid": "sec-uid",
                "labels": {
                    manifests::LEASE: f.id.to_string(),
                    manifests::MANAGED_BY: manifests::MANAGED_BY_VALUE
                }
            }
        })),
    )
}

async fn mock_destroy_delete_secret(State(f): State<DestroyFixture>) -> StatusCode {
    f.secret_deletes.fetch_add(1, Ordering::SeqCst);
    *f.secret_present.lock().unwrap() = false;
    StatusCode::OK
}

#[tokio::test]
async fn destroy_deletes_secret_even_when_pod_delete_returns_200_and_rejects_unmanaged() {
    let id = Uuid::now_v7();
    let state = DestroyFixture {
        pod_present: Arc::new(Mutex::new(true)),
        secret_present: Arc::new(Mutex::new(true)),
        pod_deletes: Arc::default(),
        secret_deletes: Arc::default(),
        id,
        include_managed_by: true,
    };
    let app = Router::new()
        .route(
            &format!("/pods/{}", Bootstrap::machine_name(id)),
            get(mock_destroy_get_pod).delete(mock_destroy_delete_pod),
        )
        .route(
            &format!("/secrets/{}", Bootstrap::machine_name(id)),
            get(mock_destroy_get_secret).delete(mock_destroy_delete_secret),
        )
        .with_state(state.clone());

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });
    let ns = Namespace {
        client: Client::new(),
        base,
        token: "fixture".into(),
    };

    // First destroy deletes BOTH pod and secret even though pod DELETE returns 200 OK.
    assert!(matches!(
        ns.destroy(id).await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(state.pod_deletes.load(Ordering::SeqCst), 1);
    assert_eq!(state.secret_deletes.load(Ordering::SeqCst), 1);
    // Second destroy sees 404 on both and succeeds.
    ns.destroy(id).await.unwrap();
    server.abort();

    // Missing managed-by label is rejected with Conflict.
    let unmanaged_state = DestroyFixture {
        pod_present: Arc::new(Mutex::new(true)),
        secret_present: Arc::new(Mutex::new(false)),
        pod_deletes: Arc::default(),
        secret_deletes: Arc::default(),
        id,
        include_managed_by: false,
    };
    let unmanaged_app = Router::new()
        .route(
            &format!("/pods/{}", Bootstrap::machine_name(id)),
            get(mock_destroy_get_pod).delete(mock_destroy_delete_pod),
        )
        .with_state(unmanaged_state);
    let socket2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base2 = format!("http://{}", socket2.local_addr().unwrap());
    let server2 = tokio::spawn(async move {
        axum::serve(socket2, unmanaged_app).await.unwrap();
    });
    let ns2 = Namespace {
        client: Client::new(),
        base: base2,
        token: "fixture".into(),
    };
    assert!(matches!(
        ns2.remove("pods", id).await,
        Err(DeployError::Conflict)
    ));
    server2.abort();
}
