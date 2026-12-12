use super::{FiremageConfig, client::Api, network::GuestRoute, vm};
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use deployer::{Bootstrap, DeployError};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    net::IpAddr,
    process::Command,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Default)]
struct Inventory {
    vm: Option<Value>,
    paged_vms: Vec<Vec<Value>>,
    paged_total: usize,
    secrets: std::collections::BTreeMap<String, String>,
    starts: u8,
    is_direct: bool,
    is_foreign: bool,
    fail_definition: bool,
}

type Fixture = (FiremageConfig, Arc<Mutex<Inventory>>);

async fn api(
    State((cfg, store)): State<Fixture>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("Bearer fixture-token") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let mut db = store.lock().unwrap();
    let path = uri.path();
    let vm_id = Uuid::from_u128(501);
    let payload = match (method.as_str(), path) {
        ("GET", "/v1/me") => json!({"admin":true,"id":cfg.owner_id}),
        ("GET", "/v1/vms/page") => {
            if db.paged_vms.is_empty() {
                let items: Vec<_> = db.vm.iter().collect();
                json!({"items":items,"total":items.len(),"resource_total":items.len(),"page":1,"per_page":10,"summary":{"running":0,"vcpus":0,"memory_mib":0}})
            } else {
                let page_num = uri
                    .query()
                    .and_then(|q| {
                        q.split('&')
                            .find_map(|pair| pair.strip_prefix("page="))
                            .and_then(|val| val.parse::<usize>().ok())
                    })
                    .unwrap_or(1);
                let items = db
                    .paged_vms
                    .get(page_num.saturating_sub(1))
                    .cloned()
                    .unwrap_or_default();
                json!({
                    "items": items,
                    "total": db.paged_total,
                    "resource_total": db.paged_total,
                    "page": page_num,
                    "per_page": 100,
                    "summary": {"running": 0, "vcpus": 0, "memory_mib": 0}
                })
            }
        }
        ("GET", p) if p == format!("/v1/networks/{}", cfg.network_id) => {
            json!({"id":cfg.network_id,"name":"workers","subnet":"192.0.2.0/24","gateway":"192.0.2.1","policy":{"mode":"firemage-only"}})
        }
        ("GET", p) if p == format!("/v1/egress/policies/{}", cfg.egress_policy_id) => {
            let connection =
                json!({"route":{"mode":"proxy","proxy":cfg.upstream_proxy_id},"dns":"server"});
            let rule = if db.is_direct {
                json!({"route":{"mode":"direct"}})
            } else {
                connection.clone()
            };
            json!({"id":cfg.egress_policy_id,"owner_id":cfg.owner_id,"alias":"workers","revision":1,"policy":{"http":{"port":3128,"rules":[{"host":"api.example","connection":rule}]},"tunnels":[{"name":"mochiba-control","listen_port":18443,"target_host":"gateway.example","target_port":443,"connection":connection}]},"vms":[],"vm_count":0})
        }
        ("PUT", p) if p.starts_with("/v1/secrets/") => {
            db.secrets
                .insert(p.to_owned(), body["value"].as_str().unwrap().into());
            json!({"revision":1})
        }
        ("POST", "/v1/vms") if db.fail_definition => {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        ("POST", "/v1/vms") => {
            let vm = json!({"id":vm_id,"owner_id":cfg.owner_id,"spec":body,"state":"defined","spec_revision":"first"});
            db.vm = Some(vm.clone());
            vm
        }
        ("POST", p) if p == format!("/v1/vms/{vm_id}/actions") => {
            let state = match body["action"].as_str() {
                Some("start") => {
                    db.starts += 1;
                    "running"
                }
                Some("stop") => "stopped",
                _ => return StatusCode::BAD_REQUEST.into_response(),
            };
            let vm = db.vm.as_mut().unwrap();
            vm["state"] = state.into();
            vm.clone()
        }
        ("DELETE", p) if p == format!("/v1/vms/{vm_id}") && !db.is_foreign => {
            assert_eq!(db.vm.take().unwrap()["state"], "stopped");
            return StatusCode::NO_CONTENT.into_response();
        }
        ("DELETE", p) if p.starts_with("/v1/secrets/") => {
            assert!(db.vm.is_none());
            return if db.secrets.remove(p).is_some() {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::NOT_FOUND
            }
            .into_response();
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(payload).into_response()
}

fn base_oci_config_json() -> Value {
    json!({
        "api": "https://compute.example",
        "token_file": "/run/secrets/firemage",
        "owner_id": Uuid::from_u128(10),
        "network_id": Uuid::from_u128(11),
        "egress_policy_id": Uuid::from_u128(12),
        "upstream_proxy_id": Uuid::from_u128(13),
        "kernel": "linux",
        "image": format!("registry.example/worker@sha256:{}", "a".repeat(64)),
        "vcpus": 2,
        "memory_mib": 4096,
        "disk_mib": 8192
    })
}

async fn fixture() -> (Api, FiremageConfig, Arc<Mutex<Inventory>>, Bootstrap) {
    let cfg: FiremageConfig = serde_json::from_value(base_oci_config_json()).unwrap();
    cfg.validate().unwrap();
    let store = Arc::new(Mutex::new(Inventory::default()));
    let app = Router::new()
        .fallback(api)
        .with_state((cfg.clone(), store.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer fixture-token".parse().unwrap());
    let api = Api {
        base: format!("http://{addr}").parse().unwrap(),
        http: reqwest::Client::builder()
            .no_proxy()
            .default_headers(headers)
            .build()
            .unwrap(),
    };
    let bootstrap = Bootstrap {
        endpoint: "https://gateway.example".into(),
        server_ca: "fixture-ca".into(),
        token: "private-enrollment".into(),
        orchestrator_config: "backend='firemage'".into(),
    };
    (api, cfg, store, bootstrap)
}

#[tokio::test]
async fn retry_keeps_one_guest_and_release_removes_private_seed() {
    let (api, cfg, store, bootstrap) = fixture().await;
    let id = Uuid::now_v7();
    api.verify_owner(cfg.owner_id).await.unwrap();
    assert!(matches!(
        api.verify_owner(Uuid::now_v7()).await,
        Err(DeployError::Conflict)
    ));
    api.provision(&cfg, id, &bootstrap).await.unwrap();
    api.provision(&cfg, id, &bootstrap).await.unwrap();
    {
        let db = store.lock().unwrap();
        let spec = &db.vm.as_ref().unwrap()["spec"];
        assert_eq!(db.starts, 1);
        assert_eq!(db.secrets.len(), 2);
        assert_eq!(spec["kind"], "job");
        assert!(spec.get("mounts").is_none());
        assert!(spec.get("boot_args").is_none());
        assert_eq!(spec["network"]["network"], cfg.network_id.to_string());
        assert_eq!(spec["egress_policies"], json!([cfg.egress_policy_id]));
        assert_eq!(spec["workload"]["command"][1], "--reuid=10001");
        assert!(
            spec["workload"]["command"]
                .as_array()
                .unwrap()
                .contains(&json!("https://gateway.example:18443"))
        );
        assert!(spec["userdata"].as_str().unwrap().contains("192.0.2.1"));
        assert!(!spec.to_string().contains("private-enrollment"));
        assert!(!spec.to_string().contains("backend='firemage'"));
    }
    {
        let mut db = store.lock().unwrap();
        db.vm.as_mut().unwrap()["spec"]["environment"]["MOCHIBA_COMPUTE_ID"] =
            "another application".into();
        db.is_foreign = true;
    }
    assert!(matches!(
        api.destroy(&cfg, id).await,
        Err(DeployError::Conflict)
    ));
    {
        let mut db = store.lock().unwrap();
        db.vm.as_mut().unwrap()["spec"]["environment"]["MOCHIBA_COMPUTE_ID"] =
            id.to_string().into();
        db.is_foreign = false;
    }
    api.destroy(&cfg, id).await.unwrap();
    api.destroy(&cfg, id).await.unwrap();
    let db = store.lock().unwrap();
    assert!(db.vm.is_none() && db.secrets.is_empty());
}

#[tokio::test]
async fn reject_direct_egress_and_rollback_secrets_on_failed_create() {
    let (api, cfg, store, bootstrap) = fixture().await;
    let id = Uuid::now_v7();
    store.lock().unwrap().is_direct = true;
    assert!(matches!(
        api.provision(&cfg, id, &bootstrap).await,
        Err(DeployError::Invalid)
    ));
    assert!(store.lock().unwrap().secrets.is_empty());
    {
        let mut db = store.lock().unwrap();
        db.is_direct = false;
        db.fail_definition = true;
    }
    assert!(matches!(
        api.provision(&cfg, id, &bootstrap).await,
        Err(DeployError::Unavailable)
    ));
    assert!(store.lock().unwrap().secrets.is_empty());
}

#[tokio::test]
async fn destroy_cleans_up_previously_leaked_secrets_without_vm() {
    let (api, cfg, store, _) = fixture().await;
    let id = Uuid::now_v7();
    let name = Bootstrap::machine_name(id);
    {
        let mut db = store.lock().unwrap();
        db.secrets
            .insert(format!("/v1/secrets/{name}-token"), "stale-token".into());
        db.secrets
            .insert(format!("/v1/secrets/{name}-config"), "stale-config".into());
    }
    api.destroy(&cfg, id).await.unwrap();
    assert!(store.lock().unwrap().secrets.is_empty());
}

#[test]
fn config_enforces_oci_disk_cap_and_mutually_exclusive_rootfs_modes() {
    let mut max_ok = base_oci_config_json();
    max_ok["disk_mib"] = json!(65_536);
    serde_json::from_value::<FiremageConfig>(max_ok)
        .unwrap()
        .validate()
        .unwrap();

    for bad_disk in [255_u32, 65_537] {
        let mut raw = base_oci_config_json();
        raw["disk_mib"] = json!(bad_disk);
        let cfg: FiremageConfig = serde_json::from_value(raw).unwrap();
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    // Mixing OCI and remote/local rootfs must fail.
    let mut mixed = base_oci_config_json();
    mixed["rootfs_local_path"] = json!("/var/lib/firemage/rootfs.ext4");
    assert!(matches!(
        serde_json::from_value::<FiremageConfig>(mixed)
            .unwrap()
            .validate(),
        Err(DeployError::Invalid)
    ));

    // Remote rootfs with disk_mib must fail.
    let mut remote_with_disk = base_oci_config_json();
    remote_with_disk.as_object_mut().unwrap().remove("image");
    remote_with_disk["rootfs_remote"] = json!({
        "url": "https://artifacts.example/rootfs.ext4",
        "sha256": "b".repeat(64)
    });
    assert!(matches!(
        serde_json::from_value::<FiremageConfig>(remote_with_disk)
            .unwrap()
            .validate(),
        Err(DeployError::Invalid)
    ));

    // Local rootfs rejects path traversal.
    let mut traversal = base_oci_config_json();
    traversal.as_object_mut().unwrap().remove("image");
    traversal.as_object_mut().unwrap().remove("disk_mib");
    traversal["rootfs_local_path"] = json!("/var/lib/firemage/../escape.ext4");
    assert!(matches!(
        serde_json::from_value::<FiremageConfig>(traversal)
            .unwrap()
            .validate(),
        Err(DeployError::Invalid)
    ));

    // Invalid boot_args rejected (multiline or NUL or > 4096 bytes).
    for bad_args in [
        String::new(),
        "console=ttyS0\nquiet".to_owned(),
        "a".repeat(4097),
    ] {
        let mut raw = base_oci_config_json();
        raw["boot_args"] = json!(bad_args);
        assert!(matches!(
            serde_json::from_value::<FiremageConfig>(raw)
                .unwrap()
                .validate(),
            Err(DeployError::Invalid)
        ));
    }
}

#[test]
fn non_oci_rootfs_specs_omit_workload_embed_userdata_and_handle_boot_args() {
    let id = Uuid::now_v7();
    let route = GuestRoute {
        endpoint: "https://gateway.example:18443".parse().unwrap(),
        address: "192.0.2.1".parse::<IpAddr>().unwrap(),
    };
    let bootstrap = Bootstrap {
        endpoint: "https://gateway.example".into(),
        server_ca: "fixture-ca".into(),
        token: "private-enrollment".into(),
        orchestrator_config: "backend='firemage'".into(),
    };

    // Remote rootfs without boot_args.
    let mut remote_raw = base_oci_config_json();
    remote_raw.as_object_mut().unwrap().remove("image");
    remote_raw.as_object_mut().unwrap().remove("disk_mib");
    remote_raw["rootfs_remote"] = json!({
        "url": "https://artifacts.example/worker-rootfs.ext4",
        "sha256": "A".repeat(64)
    });
    let remote_cfg: FiremageConfig = serde_json::from_value(remote_raw).unwrap();
    remote_cfg.validate().unwrap();
    let remote_spec = vm::definition(&remote_cfg, id, &route, &bootstrap).unwrap();

    assert!(remote_spec.get("workload").is_none());
    assert!(remote_spec.get("boot_args").is_none());
    assert_eq!(remote_spec["rootfs"]["kind"], "remote");
    assert_eq!(
        remote_spec["rootfs"]["url"],
        "https://artifacts.example/worker-rootfs.ext4"
    );
    assert_eq!(remote_spec["rootfs"]["sha256"], "a".repeat(64));
    assert_eq!(
        remote_spec["rootfs"]["connection"]["route"]["proxy"],
        remote_cfg.upstream_proxy_id.to_string()
    );
    let userdata = remote_spec["userdata"].as_str().unwrap();
    assert!(userdata.contains("setpriv --reuid=10001 --regid=10001"));
    assert!(userdata.contains("gatehouse orchestrator enroll"));
    assert!(userdata.contains("gatehouse orchestrator daemon"));
    assert!(userdata.contains("https://gateway.example:18443"));
    assert!(!remote_spec.to_string().contains("private-enrollment"));
    assert!(!remote_spec.to_string().contains("backend='firemage'"));
    let status = Command::new("/bin/sh")
        .arg("-n")
        .arg("-c")
        .arg(userdata)
        .status()
        .unwrap();
    assert!(status.success());

    // Local rootfs with explicit boot_args.
    let mut local_raw = base_oci_config_json();
    local_raw.as_object_mut().unwrap().remove("image");
    local_raw.as_object_mut().unwrap().remove("disk_mib");
    local_raw["rootfs_local_path"] = json!("/var/lib/firemage/assets/worker.ext4");
    local_raw["boot_args"] = json!("console=ttyS0 reboot=k panic=1");
    let local_cfg: FiremageConfig = serde_json::from_value(local_raw).unwrap();
    local_cfg.validate().unwrap();
    let local_spec = vm::definition(&local_cfg, id, &route, &bootstrap).unwrap();

    assert!(local_spec.get("workload").is_none());
    assert_eq!(local_spec["boot_args"], "console=ttyS0 reboot=k panic=1");
    assert_eq!(
        local_spec["rootfs"],
        json!({"kind": "local", "path": "/var/lib/firemage/assets/worker.ext4"})
    );
}

#[tokio::test]
async fn list_managed_paginates_and_filters_to_owned_mochiba_vms() {
    let (api, cfg, store, _) = fixture().await;
    let owned_p1 = Uuid::now_v7();
    let owned_p2 = Uuid::now_v7();
    let wrong_owner = Uuid::now_v7();
    let wrong_env = Uuid::now_v7();

    let make_vm = |vm_id: u128, owner_id: Uuid, name: String, env_id: String| {
        json!({
            "id": Uuid::from_u128(vm_id),
            "owner_id": owner_id,
            "state": "running",
            "spec": {
                "name": name,
                "environment": {
                    "MOCHIBA_COMPUTE_ID": env_id
                }
            }
        })
    };

    {
        let mut db = store.lock().unwrap();
        db.paged_vms = vec![
            vec![
                make_vm(
                    1,
                    cfg.owner_id,
                    Bootstrap::machine_name(owned_p1),
                    owned_p1.to_string(),
                ),
                make_vm(
                    2,
                    Uuid::from_u128(999),
                    Bootstrap::machine_name(wrong_owner),
                    wrong_owner.to_string(),
                ),
                make_vm(
                    3,
                    cfg.owner_id,
                    Bootstrap::machine_name(wrong_env),
                    Uuid::nil().to_string(),
                ),
            ],
            vec![
                make_vm(
                    4,
                    cfg.owner_id,
                    Bootstrap::machine_name(owned_p2),
                    owned_p2.to_string(),
                ),
                make_vm(
                    5,
                    cfg.owner_id,
                    "mochiba-custom-not-a-uuid".into(),
                    owned_p2.to_string(),
                ),
            ],
        ];
        db.paged_total = 5;
    }

    let managed = api.list_managed(&cfg).await.unwrap();
    let expected: BTreeSet<Uuid> = [owned_p1, owned_p2].into_iter().collect();
    assert_eq!(managed.into_iter().collect::<BTreeSet<_>>(), expected);
}
