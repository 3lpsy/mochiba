use mochiba_accounts::{ApiTokens, UserAccounts};
use mochiba_guards::MachineAccess;
use mochiba_sessions::SessionPolicy;
use mochiba_workers::WorkerReconcile;
mod portability;

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use deployer::{Backend, Bootstrap, DeployError};
use gatehouse_wire::{ActorId, RuntimeBackend, RuntimePlacement};
use mochiba_state::workers::{Record, Registry, Template};
use mochiba_state::{Gatehouse, Principal};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tower::ServiceExt;
use uuid::Uuid;
use wire_workers::{WorkerBackend, WorkerTemplate};

#[derive(Default)]
struct Driver {
    provisioned: AtomicUsize,
    bootstrap: tokio::sync::Mutex<Option<(Uuid, String)>>,
    destroyed: AtomicUsize,
}
#[async_trait::async_trait]
impl Backend for Driver {
    async fn provision(&self, id: Uuid, seed: &Bootstrap) -> Result<(), DeployError> {
        assert!(seed.token.len() >= 32);
        assert!(seed.cloud_config(id).unwrap().starts_with("#cloud-config"));
        *self.bootstrap.lock().await = Some((id, seed.token.clone()));
        self.provisioned.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn destroy(&self, _: Uuid) -> Result<(), DeployError> {
        if self.destroyed.fetch_add(1, Ordering::SeqCst) == 0 {
            Err(DeployError::Unavailable)
        } else {
            Ok(())
        }
    }
}
async fn request(
    server: &Gatehouse,
    method: &str,
    path: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let reply = mochiba_router::router(server.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = reply.status();
    let bytes = to_bytes(reply.into_body(), 65536).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn private_lease_retries_reserve_one_slot_until_backend_confirms_destruction() {
    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let (driver, other, other_token) = configure(&mut server, &admin).await;
    let id = Uuid::now_v7();
    let uri = format!("/api/v1/worker-leases/{id}");
    let body = json!({"template_id":"small","session_id":id});
    assert_eq!(
        request(&server, "PUT", &uri, &other_token, body.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(&server, "PUT", &uri, &token, body.clone()).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request(&server, "PUT", &uri, &token, body).await.0,
        StatusCode::OK
    );
    let second = format!("/api/v1/worker-leases/{}", Uuid::now_v7());
    assert_eq!(
        request(
            &server,
            "PUT",
            &second,
            &token,
            json!({"template_id":"small"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(server.store.list("enrollments", 10).await.unwrap().len(), 1);
    assert_eq!(
        request(&server, "GET", &uri, &other_token, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&server, "DELETE", &uri, &other_token, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (_, row): (_, Record) = server
        .document("worker_leases", &id.to_string())
        .await
        .unwrap();
    assert_ne!(row.compute_id, id);
    assert_eq!(driver.provisioned.load(Ordering::SeqCst), 1);
    assert!(
        server
            .ensure_worker_access(Some(&id.to_string()), Some(&other))
            .await
            .is_err()
    );
    assert_eq!(
        request(&server, "DELETE", &uri, &token, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    assert!(
        server
            .ensure_worker_access(Some(&id.to_string()), None)
            .await
            .is_err()
    );
    confirm_cleanup(&server, id).await;
    assert_eq!(
        request(&server, "GET", &uri, &token, Value::Null).await.1["state"],
        "released"
    );
}

async fn configure(server: &mut Gatehouse, admin: &Principal) -> (Arc<Driver>, Principal, String) {
    let profile = mochiba_testkit::profile();
    server
        .put_profile(admin, None, profile.clone())
        .await
        .unwrap();
    let driver = test_registry(server, profile.id);
    let other = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::default(),
        targets: std::collections::BTreeSet::default(),
    };
    server
        .create_user(
            admin,
            mochiba_accounts::CreateUser {
                principal: other.clone(),
                username: "other".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let other_token = server
        .issue_token(
            admin,
            mochiba_accounts::IssueToken {
                principal: other.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    (driver, other, other_token)
}

async fn confirm_cleanup(server: &Gatehouse, id: Uuid) {
    let slot = server
        .store
        .list("worker_slots", 1)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(
        server
            .reconcile_worker(id, &slot.id, slot.revision)
            .await
            .is_err()
    );
    assert!(
        server
            .store
            .get("worker_slots", &slot.id)
            .await
            .unwrap()
            .is_some()
    );
    server
        .reconcile_worker(id, &slot.id, slot.revision)
        .await
        .unwrap();
    assert!(
        server
            .store
            .get("worker_slots", &slot.id)
            .await
            .unwrap()
            .is_none()
    );
}

pub(crate) fn install_workflow_template(
    server: &mut Gatehouse,
    profile: gatehouse_wire::ProfileId,
) {
    test_registry(server, profile);
}
fn test_registry(server: &mut Gatehouse, profile: gatehouse_wire::ProfileId) -> Arc<Driver> {
    let driver = Arc::new(Driver::default());
    server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [(
            "small".into(),
            Template {
                summary: WorkerTemplate {
                    id: "small".into(),
                    profile_id: profile,
                    capacity: 1,
                    lifetime_seconds: 900,
                    backend: WorkerBackend::Kubernetes,
                    display_provider: None,
                    runtime_backend: None,
                    placement: None,
                    description: None,
                },
                driver: driver.clone(),
                config: "worker".into(),
                fingerprint: "test".into(),
            },
        )]
        .into(),
    });
    driver
}

#[tokio::test]
async fn worker_templates_endpoint_serializes_metadata_and_legacy_deserializes() {
    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let driver = Arc::new(Driver::default());
    server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [(
            "fc-worker".into(),
            Template {
                summary: WorkerTemplate {
                    id: "fc-worker".into(),
                    profile_id: profile.id,
                    capacity: 2,
                    lifetime_seconds: 1800,
                    backend: WorkerBackend::Firecracker,
                    display_provider: None,
                    runtime_backend: Some(RuntimeBackend::Local),
                    placement: Some(RuntimePlacement::VirtualMachine),
                    description: Some("MicroVM worker".into()),
                },
                driver,
                config: "[orchestrator]\nbackend = \"local\"\n".into(),
                fingerprint: "fp-fc".into(),
            },
        )]
        .into(),
    });

    let (status, body) = request(
        &server,
        "GET",
        "/api/v1/worker-templates",
        &token,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body.as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "fc-worker");
    assert_eq!(items[0]["backend"], "firecracker");
    assert_eq!(items[0]["runtime_backend"], "local");
    assert_eq!(items[0]["placement"], "virtual_machine");
    assert_eq!(items[0]["description"], "MicroVM worker");

    // Legacy payloads without the new optional fields still deserialize cleanly.
    let legacy: WorkerTemplate = serde_json::from_value(json!({
        "id": "legacy-k8s",
        "profile_id": profile.id,
        "backend": "kubernetes",
        "capacity": 1,
        "lifetime_seconds": 900
    }))
    .unwrap();
    assert_eq!(legacy.backend, WorkerBackend::Kubernetes);
    assert_eq!(legacy.display_provider, None);
    assert_eq!(legacy.runtime_backend, None);
    assert_eq!(legacy.placement, None);
    assert_eq!(legacy.description, None);
}

#[tokio::test]
async fn configure_worker_templates_exposes_provisioner_and_runtime_layers() {
    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let temp = tempfile::TempDir::new().unwrap();
    let ca_file = temp.path().join("ca.pem");
    std::fs::write(&ca_file, server.authority.ca_certificate_pem()).unwrap();

    let pinned_harness = format!("registry.example/harness@sha256:{}", "d".repeat(64));
    let k8s_toml = temp.path().join("k8s-worker.toml");
    std::fs::write(
        &k8s_toml,
        format!(
            "[orchestrator]\nbackend = \"kubernetes\"\n\n[kubernetes]\napi_url = \"https://k8s.example\"\nnamespace = \"mochiba-sessions\"\ndefault_image = \"{pinned_harness}\"\n\n[harness.opencode]\nenabled = false\n"
        ),
    )
    .unwrap();

    let firemage_toml = temp.path().join("firemage-worker.toml");
    std::fs::write(&firemage_toml, "[orchestrator]\nbackend = \"firemage\"\n").unwrap();

    let catalog = temp.path().join("templates.json");
    std::fs::write(
        &catalog,
        json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [
                {
                    "id": "k8s-in-k8s",
                    "profile_id": profile.id,
                    "capacity": 3,
                    "lifetime_seconds": 1800,
                    "worker_config_file": k8s_toml,
                    "description": "K8s pod running K8s session pods",
                    "backend": {
                        "kind": "kubernetes",
                        "api": "https://k8s.example",
                        "namespace": "mochiba-workers",
                        "token_file": "/var/run/secrets/kubernetes.io/serviceaccount/token",
                        "ca_file": "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt",
                        "image": format!("registry.example/worker@sha256:{}", "a".repeat(64)),
                        "cpu_millis": 1000,
                        "memory_mib": 2048,
                        "service_account": "worker-orchestrator",
                        "automount_service_account_token": true
                    }
                },
                {
                    "id": "firemage-guest",
                    "profile_id": profile.id,
                    "capacity": 2,
                    "lifetime_seconds": 1200,
                    "worker_config_file": firemage_toml,
                    "description": "Firemage microVM worker",
                    "backend": {
                        "kind": "firemage",
                        "api": "https://firemage.example",
                        "owner_id": Uuid::from_u128(10),
                        "token_file": "/run/secrets/firemage",
                        "network_id": Uuid::from_u128(11),
                        "egress_policy_id": Uuid::from_u128(12),
                        "upstream_proxy_id": Uuid::from_u128(13),
                        "kernel": "linux",
                        "image": format!("registry.example/worker@sha256:{}", "b".repeat(64)),
                        "vcpus": 2,
                        "memory_mib": 4096,
                        "disk_mib": 8192
                    }
                }
            ]
        })
        .to_string(),
    )
    .unwrap();

    server.configure_worker_templates(&catalog).await.unwrap();
    let (status, body) = request(
        &server,
        "GET",
        "/api/v1/worker-templates",
        &token,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let templates: Vec<WorkerTemplate> = serde_json::from_value(body).unwrap();
    let by_id: BTreeMap<_, _> = templates.into_iter().map(|t| (t.id.clone(), t)).collect();
    assert_eq!(by_id.len(), 2);

    let k8s = &by_id["k8s-in-k8s"];
    assert_eq!(k8s.backend, WorkerBackend::Kubernetes);
    assert_eq!(k8s.runtime_backend, Some(RuntimeBackend::Kubernetes));
    assert_eq!(k8s.placement, Some(RuntimePlacement::KubernetesPod));
    assert_eq!(
        k8s.description.as_deref(),
        Some("K8s pod running K8s session pods")
    );

    let fm = &by_id["firemage-guest"];
    assert_eq!(fm.backend, WorkerBackend::Firemage);
    assert_eq!(fm.runtime_backend, Some(RuntimeBackend::Firemage));
    assert_eq!(fm.placement, Some(RuntimePlacement::VirtualMachine));
    assert_eq!(fm.description.as_deref(), Some("Firemage microVM worker"));
}

#[tokio::test]
async fn configure_worker_templates_exposes_ssh_template_metadata() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let temp = tempfile::TempDir::new().unwrap();
    let ca_file = temp.path().join("ca.pem");
    std::fs::write(&ca_file, server.authority.ca_certificate_pem()).unwrap();

    let key_file = temp.path().join("ssh_id_ed25519");
    std::fs::write(&key_file, "dummy-test-key\n").unwrap();
    std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600)).unwrap();

    let known_hosts = temp.path().join("known_hosts");
    std::fs::write(
        &known_hosts,
        "ssh-node.example ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey\n",
    )
    .unwrap();
    std::fs::set_permissions(&known_hosts, std::fs::Permissions::from_mode(0o644)).unwrap();

    let ssh_toml = temp.path().join("ssh-worker.toml");
    std::fs::write(&ssh_toml, "[orchestrator]\nbackend = \"local\"\n").unwrap();

    let catalog = temp.path().join("ssh-templates.json");
    std::fs::write(
        &catalog,
        json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [
                {
                    "id": "ssh-linux-host",
                    "profile_id": profile.id,
                    "capacity": 2,
                    "lifetime_seconds": 3600,
                    "worker_config_file": ssh_toml,
                    "description": "Ephemeral SSH host orchestrator",
                    "backend": {
                        "kind": "ssh",
                        "host": "ssh-node.example",
                        "username": "mochiba",
                        "identity_file": key_file,
                        "known_hosts_file": known_hosts,
                        "remote_base_dir": "/var/lib/mochiba-ssh",
                        "remote_gatehouse_bin": "/usr/local/bin/gatehouse"
                    }
                }
            ]
        })
        .to_string(),
    )
    .unwrap();

    server.configure_worker_templates(&catalog).await.unwrap();
    let (status, body) = request(
        &server,
        "GET",
        "/api/v1/worker-templates",
        &token,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let templates: Vec<WorkerTemplate> = serde_json::from_value(body).unwrap();
    assert_eq!(templates.len(), 1);
    let ssh = &templates[0];
    assert_eq!(ssh.id, "ssh-linux-host");
    assert_eq!(ssh.backend, WorkerBackend::Ssh);
    assert_eq!(ssh.runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(ssh.placement, Some(RuntimePlacement::Host));
    assert_eq!(
        ssh.description.as_deref(),
        Some("Ephemeral SSH host orchestrator")
    );
}

#[tokio::test]
async fn configure_worker_templates_exposes_external_backend_and_display_provider() {
    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let temp = tempfile::TempDir::new().unwrap();
    let ca_file = temp.path().join("ca.pem");
    std::fs::write(&ca_file, server.authority.ca_certificate_pem()).unwrap();

    let external_toml = temp.path().join("external-worker.toml");
    std::fs::write(
        &external_toml,
        "[orchestrator]\nbackend = \"local\"\nplacement = \"virtual_machine\"\n",
    )
    .unwrap();

    let catalog = temp.path().join("templates.json");
    std::fs::write(
        &catalog,
        json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [{
                "id": "proxmox-bridge",
                "profile_id": profile.id,
                "capacity": 4,
                "lifetime_seconds": 3600,
                "worker_config_file": external_toml,
                "description": "External Proxmox bridge worker",
                "backend": {
                    "kind": "external",
                    "endpoint": "https://bridge.example/proxmox",
                    "ca_file": "/etc/gatehouse/bridge-ca.pem",
                    "token_file": "/run/secrets/bridge-token",
                    "display_provider": "proxmox",
                    "provider_config": {"node": "pve1"}
                }
            }]
        })
        .to_string(),
    )
    .unwrap();

    server.configure_worker_templates(&catalog).await.unwrap();
    let (status, body) = request(
        &server,
        "GET",
        "/api/v1/worker-templates",
        &token,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let raw_items = body.as_array().unwrap();
    assert_eq!(raw_items.len(), 1);
    assert_eq!(raw_items[0]["id"], "proxmox-bridge");
    assert_eq!(raw_items[0]["backend"], "external");
    assert_eq!(raw_items[0]["display_provider"], "proxmox");

    let templates: Vec<WorkerTemplate> = serde_json::from_value(body).unwrap();
    assert_eq!(templates[0].backend, WorkerBackend::External);
    assert_eq!(templates[0].display_provider.as_deref(), Some("proxmox"));
    assert_eq!(templates[0].runtime_backend, Some(RuntimeBackend::Local));
    assert_eq!(
        templates[0].placement,
        Some(RuntimePlacement::VirtualMachine)
    );
    assert_eq!(
        templates[0].description.as_deref(),
        Some("External Proxmox bridge worker")
    );
}

#[tokio::test]
async fn configure_worker_templates_exposes_aws_ec2_provisioner() {
    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let temp = tempfile::TempDir::new().unwrap();
    let ca_file = temp.path().join("ca.pem");
    std::fs::write(&ca_file, server.authority.ca_certificate_pem()).unwrap();

    let pinned_harness = format!("registry.example/harness@sha256:{}", "d".repeat(64));
    let aws_toml = temp.path().join("aws-worker.toml");
    std::fs::write(
        &aws_toml,
        format!(
            "[orchestrator]\nbackend = \"docker\"\n[docker]\nnetwork = \"bridge\"\ndefault_image = \"{pinned_harness}\"\n"
        ),
    )
    .unwrap();

    let catalog = temp.path().join("templates.json");
    std::fs::write(
        &catalog,
        json!({
            "endpoint": "https://gateway.example",
            "server_ca_file": ca_file,
            "templates": [{
                "id": "aws-ec2-guest",
                "profile_id": profile.id,
                "capacity": 4,
                "lifetime_seconds": 3600,
                "worker_config_file": aws_toml,
                "description": "AWS EC2 Docker worker",
                "backend": {
                    "kind": "aws_ec2",
                    "region": "us-east-1",
                    "owner_id": "gatehouse-prod",
                    "credentials_file": "/run/secrets/aws-ec2.json",
                    "ami_id": "ami-0123456789abcdef0",
                    "instance_type": "t3.small",
                    "allowed_instance_types": ["t3.small"],
                    "subnet_id": "subnet-0123456789abcdef0",
                    "security_group_ids": ["sg-0123456789abcdef0"],
                    "root_volume_gib": 20,
                    "max_lifetime_seconds": 3600
                }
            }]
        })
        .to_string(),
    )
    .unwrap();

    server.configure_worker_templates(&catalog).await.unwrap();
    let (status, body) = request(
        &server,
        "GET",
        "/api/v1/worker-templates",
        &token,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let templates: Vec<WorkerTemplate> = serde_json::from_value(body).unwrap();
    assert_eq!(templates.len(), 1);
    let aws = &templates[0];
    assert_eq!(aws.id, "aws-ec2-guest");
    assert_eq!(aws.backend, WorkerBackend::AwsEc2);
    assert_eq!(aws.runtime_backend, Some(RuntimeBackend::Docker));
    assert_eq!(aws.placement, Some(RuntimePlacement::VirtualMachine));
    assert_eq!(aws.description.as_deref(), Some("AWS EC2 Docker worker"));
}

#[tokio::test]
async fn reconcile_orphans_reaps_old_v7_orphans_preserves_live_recent_non_v7_and_deduplicates() {
    struct OrphanDriver {
        managed: Vec<Uuid>,
        destroyed: Arc<tokio::sync::Mutex<Vec<Uuid>>>,
    }

    #[async_trait::async_trait]
    impl Backend for OrphanDriver {
        async fn provision(&self, _: Uuid, _: &Bootstrap) -> Result<(), DeployError> {
            Ok(())
        }
        async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
            self.destroyed.lock().await.push(id);
            Ok(())
        }
        async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
            Ok(self.managed.clone())
        }
    }

    let (_dir, mut server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    // First reserve a live worker lease so we have a real active compute_id in the store.
    let live_driver = test_registry(&mut server, profile.id);
    let live_lease_id = Uuid::now_v7();
    let (status, _) = request(
        &server,
        "PUT",
        &format!("/api/v1/worker-leases/{live_lease_id}"),
        &token,
        json!({"template_id": "small"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, live_record): (_, Record) = server
        .document("worker_leases", &live_lease_id.to_string())
        .await
        .unwrap();
    let live_compute_id = live_record.compute_id;
    let _ = live_driver;

    let now_secs = mochiba_state::now();
    let old_ts = uuid::Timestamp::from_unix(uuid::NoContext, now_secs.saturating_sub(180), 0);
    let old_orphan_a = Uuid::new_v7(old_ts);
    let old_orphan_shared = Uuid::new_v7(old_ts);
    let recent_v7 = Uuid::now_v7();
    let non_v7 = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();

    let destroyed = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let driver_a = Arc::new(OrphanDriver {
        managed: vec![
            live_compute_id,
            old_orphan_a,
            old_orphan_shared,
            recent_v7,
            non_v7,
        ],
        destroyed: destroyed.clone(),
    });
    let driver_b = Arc::new(OrphanDriver {
        managed: vec![old_orphan_shared],
        destroyed: destroyed.clone(),
    });

    let make_template = |id: &str, driver: Arc<dyn Backend>| Template {
        summary: WorkerTemplate {
            id: id.into(),
            profile_id: profile.id,
            capacity: 2,
            lifetime_seconds: 900,
            backend: WorkerBackend::Kubernetes,
            display_provider: None,
            runtime_backend: Some(RuntimeBackend::Local),
            placement: Some(RuntimePlacement::KubernetesPod),
            description: None,
        },
        driver,
        config: "[orchestrator]\nbackend = \"local\"\n".into(),
        fingerprint: "fp".into(),
    };

    server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [
            ("pool-a".into(), make_template("pool-a", driver_a)),
            ("pool-b".into(), make_template("pool-b", driver_b)),
        ]
        .into(),
    });

    server.reconcile_orphans().await.unwrap();

    let mut reaped = destroyed.lock().await.clone();
    reaped.sort();
    let mut expected = vec![old_orphan_a, old_orphan_shared];
    expected.sort();
    assert_eq!(reaped, expected);
}

#[tokio::test]
async fn worker_controller_shutdown_interrupts_slow_startup_orphan_reconciliation() {
    struct HangingDriver;

    #[async_trait::async_trait]
    impl Backend for HangingDriver {
        async fn provision(&self, _: Uuid, _: &Bootstrap) -> Result<(), DeployError> {
            Ok(())
        }
        async fn destroy(&self, _: Uuid) -> Result<(), DeployError> {
            Ok(())
        }
        async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
            std::future::pending::<()>().await;
            Ok(Vec::new())
        }
    }

    let (_dir, mut server, admin, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [(
            "slow".into(),
            Template {
                summary: WorkerTemplate {
                    id: "slow".into(),
                    profile_id: profile.id,
                    capacity: 1,
                    lifetime_seconds: 900,
                    backend: WorkerBackend::Firemage,
                    display_provider: None,
                    runtime_backend: Some(RuntimeBackend::Firemage),
                    placement: Some(RuntimePlacement::VirtualMachine),
                    description: None,
                },
                driver: Arc::new(HangingDriver),
                config: "[orchestrator]\nbackend = \"firemage\"\n".into(),
                fingerprint: "fp".into(),
            },
        )]
        .into(),
    });

    let (tx, mut rx) = tokio::sync::watch::channel(false);
    let controller = tokio::spawn(async move {
        server.run_worker_controller(&mut rx).await;
    });

    tokio::task::yield_now().await;
    tx.send(true).unwrap();

    tokio::time::timeout(Duration::from_secs(2), controller)
        .await
        .expect("worker controller should stop promptly on shutdown")
        .unwrap();
}

struct TwoStepDriver {
    managed: Vec<Uuid>,
    calls: Arc<tokio::sync::Mutex<Vec<Uuid>>>,
    fail_first_destroy: bool,
}

#[async_trait::async_trait]
impl Backend for TwoStepDriver {
    async fn provision(&self, _: Uuid, _: &Bootstrap) -> Result<(), DeployError> {
        Ok(())
    }
    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        let mut guard = self.calls.lock().await;
        let seen = guard.iter().filter(|&&item| item == id).count();
        guard.push(id);
        if self.fail_first_destroy && seen == 0 {
            Err(DeployError::Unavailable)
        } else {
            Ok(())
        }
    }
    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        Ok(self.managed.clone())
    }
}

fn orphan_test_template(
    id: &str,
    profile_id: gatehouse_wire::ProfileId,
    backend: WorkerBackend,
    fingerprint: &str,
    driver: Arc<dyn Backend>,
) -> Template {
    Template {
        summary: WorkerTemplate {
            id: id.into(),
            profile_id,
            capacity: 2,
            lifetime_seconds: 900,
            backend,
            display_provider: None,
            runtime_backend: Some(RuntimeBackend::Local),
            placement: Some(RuntimePlacement::VirtualMachine),
            description: None,
        },
        driver,
        config: "[orchestrator]\nbackend = \"local\"\n".into(),
        fingerprint: fingerprint.into(),
    }
}

#[tokio::test]
async fn reconcile_orphans_handles_two_step_destroy_distinct_fingerprints_and_dangling_slots() {
    let (_dir, mut server, admin, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    // Insert a dangling worker_slots entry referencing a nonexistent lease.
    let missing_lease_id = Uuid::now_v7();
    server
        .store
        .apply(vec![
            mochiba_state::service::change(
                "worker_slots",
                "dangling-slot",
                None,
                &missing_lease_id,
            )
            .unwrap(),
        ])
        .await
        .unwrap();

    let old_ts =
        uuid::Timestamp::from_unix(uuid::NoContext, mochiba_state::now().saturating_sub(180), 0);
    let k8s_orphan = Uuid::new_v7(old_ts);
    let shared_uri_orphan = Uuid::new_v7(old_ts);

    let k8s_calls = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let first_libvirt_calls = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let second_libvirt_calls = Arc::new(tokio::sync::Mutex::new(Vec::new()));

    server.workers = Arc::new(Registry {
        ca: "test".into(),
        endpoint: "https://gateway.example".into(),
        templates: [
            (
                "k8s-two-step".into(),
                orphan_test_template(
                    "k8s-two-step",
                    profile.id,
                    WorkerBackend::Kubernetes,
                    "fp-k8s",
                    Arc::new(TwoStepDriver {
                        managed: vec![k8s_orphan],
                        calls: k8s_calls.clone(),
                        fail_first_destroy: true,
                    }),
                ),
            ),
            (
                "libvirt-pool-a".into(),
                orphan_test_template(
                    "libvirt-pool-a",
                    profile.id,
                    WorkerBackend::Libvirt,
                    "fp-libvirt-dir-a",
                    Arc::new(TwoStepDriver {
                        managed: vec![shared_uri_orphan],
                        calls: first_libvirt_calls.clone(),
                        fail_first_destroy: false,
                    }),
                ),
            ),
            (
                "libvirt-pool-b".into(),
                orphan_test_template(
                    "libvirt-pool-b",
                    profile.id,
                    WorkerBackend::Libvirt,
                    "fp-libvirt-dir-b",
                    Arc::new(TwoStepDriver {
                        managed: vec![shared_uri_orphan],
                        calls: second_libvirt_calls.clone(),
                        fail_first_destroy: false,
                    }),
                ),
            ),
        ]
        .into(),
    });

    // Pass 1: dangling slot is skipped; K8s destroy returns Unavailable; BOTH libvirt pools clean up.
    server.reconcile_orphans().await.unwrap();
    assert_eq!(k8s_calls.lock().await.as_slice(), &[k8s_orphan]);
    assert_eq!(
        first_libvirt_calls.lock().await.as_slice(),
        &[shared_uri_orphan]
    );
    assert_eq!(
        second_libvirt_calls.lock().await.as_slice(),
        &[shared_uri_orphan]
    );

    // Pass 2: K8s orphan is retried and succeeds on the second pass.
    server.reconcile_orphans().await.unwrap();
    assert_eq!(k8s_calls.lock().await.as_slice(), &[k8s_orphan, k8s_orphan]);
}
