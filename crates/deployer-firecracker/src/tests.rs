use std::collections::HashSet;
use std::fs;
use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use deployer::{Backend, Bootstrap, DeployError};
use http::{Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::server::conn::http1 as server_http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::net::UnixListener;
use uuid::Uuid;

use crate::api::FirecrackerApiClient;
use crate::config::{
    FirecrackerConfig, FirecrackerJailerConfig, FirecrackerNetworkConfig,
    FirecrackerStaticIpv4Config,
};
use crate::layout::{
    LeaseMetadata, VmLayout, ensure_under_state_dir, lease_file_path, leases_dir, read_lease,
    staging_dir, write_lease_create_new,
};
use crate::procfs::{
    capture_start_time_ticks, is_verified_alive, parse_proc_stat, stop_verified_vmm,
};
use crate::seed::build_seed_ext4;
use crate::tap::TapManager;

const SAMPLE_DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn short_tempdir() -> tempfile::TempDir {
    // Keep Unix socket paths under Linux's 108-byte SUN_LEN when CI sets a long TMPDIR.
    if std::env::temp_dir().as_os_str().len() > 24
        && let Ok(dir) = tempfile::Builder::new().prefix("m-").tempdir_in("/tmp")
    {
        return dir;
    }
    tempfile::Builder::new().prefix("m-").tempdir().unwrap()
}

fn base_oci_config(state_dir: PathBuf) -> FirecrackerConfig {
    FirecrackerConfig {
        firecracker_bin: PathBuf::from("/usr/bin/firecracker"),
        state_dir,
        jailer: None,
        kernel_image_path: PathBuf::from("/var/lib/mochiba/vmlinux"),
        kernel_image_sha256: Some(SAMPLE_DIGEST.to_owned()),
        boot_args: None,
        image: Some(format!(
            "registry.example.invalid/gatehouse/worker@sha256:{SAMPLE_DIGEST}"
        )),
        rootfs_size_mib: Some(4096),
        rootfs_image_path: None,
        rootfs_image_sha256: None,
        vcpus: 2,
        memory_mib: 1024,
        network: FirecrackerNetworkConfig {
            tap_prefix: "mfc".to_owned(),
            bridge: Some("br-workers".to_owned()),
            static_ipv4: None,
        },
        ip_helper_bin: None,
        oras_bin: None,
        mkfs_ext4_bin: None,
    }
}

fn base_byo_config(state_dir: PathBuf) -> FirecrackerConfig {
    let mut cfg = base_oci_config(state_dir);
    cfg.image = None;
    cfg.rootfs_size_mib = None;
    cfg.rootfs_image_path = Some(PathBuf::from("/var/lib/mochiba/rootfs.ext4"));
    cfg.rootfs_image_sha256 = Some(SAMPLE_DIGEST.to_owned());
    cfg.network.bridge = None;
    cfg.network.static_ipv4 = Some(FirecrackerStaticIpv4Config {
        subnet_cidr: "172.30.0.0/29".to_owned(),
        gateway_ip: Ipv4Addr::new(172, 30, 0, 1),
        dns_servers: vec![Ipv4Addr::new(1, 1, 1, 1)],
    });
    cfg
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gatehouse.example.invalid".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTEST\n-----END CERTIFICATE-----\n".to_owned(),
        token: "secret-bootstrap-token-for-firecracker-test".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    }
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn config_validation_enforces_modes_boot_args_static_ipv4_and_jailer_root_guard() {
    let oci = base_oci_config(PathBuf::from("/var/lib/mochiba/fc"));
    assert!(oci.validate().is_ok());
    let oci_args = oci.effective_boot_args(None).unwrap();
    assert!(oci_args.contains("init=/gatehouse-worker-init"));
    assert!(oci_args.contains("ip=dhcp"));

    // Custom boot_args overriding init= in OCI mode must be rejected.
    let mut conflict_init = oci.clone();
    conflict_init.boot_args = Some("console=ttyS0 init=/bin/sh".to_owned());
    assert!(matches!(
        conflict_init.validate(),
        Err(DeployError::Invalid)
    ));

    // Mutual exclusion: OCI + rootfs_image_path or rootfs_image_sha256 rejected.
    let mut both = oci.clone();
    both.rootfs_image_path = Some(PathBuf::from("/var/lib/mochiba/r.ext4"));
    assert!(matches!(both.validate(), Err(DeployError::Invalid)));

    let mut oci_with_rootfs_sha = oci.clone();
    oci_with_rootfs_sha.rootfs_image_sha256 = Some(SAMPLE_DIGEST.to_owned());
    assert!(matches!(
        oci_with_rootfs_sha.validate(),
        Err(DeployError::Invalid)
    ));

    // BYO mode validation & effective boot args.
    let byo = base_byo_config(PathBuf::from("/var/lib/mochiba/fc"));
    assert!(byo.validate().is_ok());
    let byo_args = byo
        .effective_boot_args(Some(Ipv4Addr::new(172, 30, 0, 2)))
        .unwrap();
    assert!(byo_args.contains("mochiba.seed=1"));
    assert!(byo_args.contains("ip=172.30.0.2::172.30.0.1:255.255.255.248::eth0:off"));

    // BYO mode rejects rootfs_size_mib.
    let mut byo_size = byo.clone();
    byo_size.rootfs_size_mib = Some(4096);
    assert!(matches!(byo_size.validate(), Err(DeployError::Invalid)));

    // Static IPv4 subnet/gateway/DNS bounds.
    let mut bad_gw_net = byo.clone();
    bad_gw_net.network.static_ipv4.as_mut().unwrap().gateway_ip = Ipv4Addr::new(172, 30, 0, 0);
    assert!(matches!(bad_gw_net.validate(), Err(DeployError::Invalid)));

    let mut bad_gw_bcast = byo.clone();
    bad_gw_bcast
        .network
        .static_ipv4
        .as_mut()
        .unwrap()
        .gateway_ip = Ipv4Addr::new(172, 30, 0, 7);
    assert!(matches!(bad_gw_bcast.validate(), Err(DeployError::Invalid)));

    let mut bad_prefix = byo.clone();
    bad_prefix.network.static_ipv4.as_mut().unwrap().subnet_cidr = "172.30.0.0/31".to_owned();
    assert!(matches!(bad_prefix.validate(), Err(DeployError::Invalid)));

    let mut too_many_dns = byo.clone();
    too_many_dns
        .network
        .static_ipv4
        .as_mut()
        .unwrap()
        .dns_servers = vec![
        Ipv4Addr::new(1, 1, 1, 1),
        Ipv4Addr::new(8, 8, 8, 8),
        Ipv4Addr::new(9, 9, 9, 9),
        Ipv4Addr::new(4, 2, 2, 1),
    ];
    assert!(matches!(too_many_dns.validate(), Err(DeployError::Invalid)));

    // Must configure either bridge or static_ipv4.
    let mut no_net = oci.clone();
    no_net.network.bridge = None;
    no_net.network.static_ipv4 = None;
    assert!(matches!(no_net.validate(), Err(DeployError::Invalid)));

    // Jailer forbids uid/gid 0 unless allow_root = true.
    let mut root_jail = oci.clone();
    root_jail.jailer = Some(FirecrackerJailerConfig {
        bin: PathBuf::from("/usr/bin/jailer"),
        uid: 0,
        gid: 1000,
        allow_root: false,
    });
    assert!(matches!(root_jail.validate(), Err(DeployError::Invalid)));
    root_jail.jailer.as_mut().unwrap().allow_root = true;
    assert!(root_jail.validate().is_ok());

    // Serde deny_unknown_fields rejects unknown keys.
    let unknown_json = serde_json::json!({
        "firecracker_bin": "/usr/bin/firecracker",
        "state_dir": "/var/lib/mochiba/fc",
        "kernel_image_path": "/var/lib/mochiba/vmlinux",
        "image": format!("registry.example.invalid/worker@sha256:{SAMPLE_DIGEST}"),
        "vcpus": 2,
        "memory_mib": 1024,
        "network": { "tap_prefix": "mfc", "bridge": "br0" },
        "extra_bad_field": true
    });
    assert!(serde_json::from_value::<FirecrackerConfig>(unknown_json).is_err());
}

#[tokio::test]
async fn static_ipv4_allocator_is_collision_free_persisted_and_detects_exhaustion() {
    let dir = short_tempdir();
    let state_dir = fs::canonicalize(dir.path()).unwrap().join("state");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    // /30 has 4 addresses: .0 (net), .1 (gw), .2 (only usable guest), .3 (broadcast).
    let mut cfg = base_byo_config(state_dir.clone());
    cfg.network.static_ipv4 = Some(FirecrackerStaticIpv4Config {
        subnet_cidr: "172.30.1.0/30".to_owned(),
        gateway_ip: Ipv4Addr::new(172, 30, 1, 1),
        dns_servers: vec![Ipv4Addr::new(1, 1, 1, 1)],
    });
    cfg.ensure_state_dir().await.unwrap();

    let id1 = Uuid::now_v7();
    let id2 = Uuid::now_v7();
    let layout1 = VmLayout::resolve(&cfg, id1);
    let layout2 = VmLayout::resolve(&cfg, id2);

    let lease1 = cfg
        .reserve_lease(id1, &layout1, "mfc11111111")
        .await
        .unwrap();
    assert_eq!(lease1.guest_ip, Some(Ipv4Addr::new(172, 30, 1, 2)));

    // Persisted file exists outside chroot with 0o600 permissions.
    let path1 = lease_file_path(&state_dir, id1);
    assert_eq!(
        fs::metadata(&path1).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(read_lease(&path1).unwrap(), Some(lease1));

    // Pool is now exhausted -> second reservation fails with Conflict.
    assert!(matches!(
        cfg.reserve_lease(id2, &layout2, "mfc22222222").await,
        Err(DeployError::Conflict)
    ));

    // Duplicate ID on larger pool still returns Conflict, and concurrent allocations stay unique.
    fs::remove_file(&path1).unwrap();
    cfg.network.static_ipv4.as_mut().unwrap().subnet_cidr = "172.30.2.0/28".to_owned();
    cfg.network.static_ipv4.as_mut().unwrap().gateway_ip = Ipv4Addr::new(172, 30, 2, 1);

    let mut handles = Vec::new();
    for _ in 0..6 {
        let cfg_clone = cfg.clone();
        handles.push(tokio::spawn(async move {
            let id = Uuid::now_v7();
            let layout = VmLayout::resolve(&cfg_clone, id);
            cfg_clone
                .reserve_lease(id, &layout, "mfc00000001")
                .await
                .unwrap()
                .guest_ip
                .unwrap()
        }));
    }
    let mut allocated = HashSet::new();
    for handle in handles {
        let ip = handle.await.unwrap();
        assert!(allocated.insert(ip), "duplicate IPv4 allocated: {ip}");
    }
    assert_eq!(allocated.len(), 6);
}

#[tokio::test]
async fn layout_jail_ownership_and_seed_ext4_staging_cleanup() {
    let dir = short_tempdir();
    let state_dir = fs::canonicalize(dir.path()).unwrap().join("state");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let uid = nix::unistd::geteuid().as_raw();
    let gid = nix::unistd::getegid().as_raw();
    let mut cfg = base_byo_config(state_dir.clone());
    cfg.jailer = Some(FirecrackerJailerConfig {
        bin: PathBuf::from("/usr/bin/jailer"),
        uid,
        gid,
        allow_root: uid == 0 || gid == 0,
    });
    cfg.ensure_state_dir().await.unwrap();

    let id = Uuid::now_v7();
    let layout = VmLayout::resolve(&cfg, id);
    layout.create_dirs().unwrap();
    assert_eq!(layout.api_socket_vmm, PathBuf::from("/run/api.sock"));
    assert_eq!(layout.rootfs_vmm, PathBuf::from("/resources/rootfs.ext4"));
    assert_eq!(layout.seed_vmm, PathBuf::from("/resources/seed.ext4"));

    let cmd = layout.build_vmm_command(&cfg).unwrap();
    assert_eq!(cmd.program, PathBuf::from("/usr/bin/jailer"));
    assert!(cmd.args.contains(&"--chroot-base-dir".to_owned()));
    assert!(cmd.args.contains(&"/run/api.sock".to_owned()));

    // Mock mkfs.ext4 verifies 0o400 seed files in out-of-chroot staging dir.
    let mock_mkfs = dir.path().join("mock-mkfs");
    write_exec(
        &mock_mkfs,
        "#!/bin/sh\nset -eu\nSTAGE=\"\"\nDEST=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -d) STAGE=\"$2\"; shift 2 ;;\n    -L|-m|-E) shift 2 ;;\n    -q|-F) shift ;;\n    *) if [ -z \"$DEST\" ]; then DEST=\"$1\"; fi; shift ;;\n  esac\ndone\ntest -f \"$STAGE/token\"\ntest -f \"$STAGE/ca.pem\"\ntest -f \"$STAGE/worker.toml\"\ntest -f \"$STAGE/endpoint\"\ntest -f \"$STAGE/machine-name\"\ntest -f \"$STAGE/resolv.conf\"\nprintf 'SEEDEXT4' > \"$DEST\"\n",
    );

    let stage_root = staging_dir(&state_dir);
    build_seed_ext4(
        &stage_root,
        &layout.seed_host,
        id,
        &sample_bootstrap(),
        &[Ipv4Addr::new(1, 1, 1, 1)],
        &mock_mkfs,
    )
    .await
    .unwrap();
    assert_eq!(fs::read(&layout.seed_host).unwrap(), b"SEEDEXT4");
    assert_eq!(
        fs::metadata(&layout.seed_host)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    // Staging directory must be removed immediately after build.
    assert_eq!(fs::read_dir(&stage_root).unwrap().count(), 0);

    // Stage kernel & rootfs so apply_jail_ownership covers run, resources, kernel, rootfs, seed.
    fs::write(layout.kernel_staged_host.as_ref().unwrap(), b"kernel").unwrap();
    fs::write(&layout.rootfs_host, b"rootfs").unwrap();
    layout
        .apply_jail_ownership(cfg.jailer.as_ref().unwrap(), true)
        .unwrap();

    // Failing mkfs must also clean up staging directory and partial file.
    let fail_mkfs = dir.path().join("fail-mkfs");
    write_exec(&fail_mkfs, "#!/bin/sh\nexit 1\n");
    let fail_dest = dir.path().join("fail-seed.ext4");
    assert!(
        build_seed_ext4(
            &stage_root,
            &fail_dest,
            Uuid::now_v7(),
            &sample_bootstrap(),
            &[],
            &fail_mkfs,
        )
        .await
        .is_err()
    );
    assert_eq!(fs::read_dir(&stage_root).unwrap().count(), 0);
    assert!(!fail_dest.exists());
}

#[tokio::test]
async fn tap_manager_includes_jailer_owner_args_and_handles_allocate_release() {
    let dir = short_tempdir();
    let log_file = dir.path().join("ip.log");
    let mock_ip = dir.path().join("mock-ip");
    write_exec(
        &mock_ip,
        &format!(
            "#!/bin/sh\nset -eu\necho \"$*\" >> '{}'\nif [ \"$1\" = \"link\" ] && [ \"$2\" = \"del\" ] && [ \"$4\" = \"missing0\" ]; then\n  echo 'Cannot find device \"missing0\"' >&2\n  exit 1\nfi\n",
            log_file.display()
        ),
    );

    let mut cfg = base_oci_config(dir.path().to_path_buf());
    cfg.ip_helper_bin = Some(mock_ip);
    cfg.jailer = Some(FirecrackerJailerConfig {
        bin: PathBuf::from("/usr/bin/jailer"),
        uid: 10001,
        gid: 10001,
        allow_root: false,
    });

    let mgr = TapManager::from_config(&cfg);
    let id = Uuid::now_v7();
    let derived = mgr.derive(id);
    assert!(derived.host_dev_name.len() <= 15);
    assert!(derived.host_dev_name.starts_with("mfc"));
    assert!(derived.guest_mac.starts_with("02:"));

    let args = mgr.tuntap_add_args(&derived.host_dev_name);
    assert_eq!(
        args,
        vec![
            "tuntap",
            "add",
            "dev",
            derived.host_dev_name.as_str(),
            "mode",
            "tap",
            "user",
            "10001",
            "group",
            "10001",
        ]
    );

    let alloc = mgr.allocate(id).await.unwrap();
    assert_eq!(alloc, derived);
    mgr.release(&alloc.host_dev_name).await.unwrap();
    // Missing device is treated idempotently as success.
    mgr.release("missing0").await.unwrap();

    let log = fs::read_to_string(&log_file).unwrap();
    assert!(log.contains("user 10001 group 10001"));
    assert!(log.contains("master br-workers"));
    assert!(log.contains(" up\n"));
    assert!(log.contains("link del dev"));
}

#[tokio::test]
async fn procfs_parses_comm_with_parens_and_guards_against_recycled_pids() {
    let stat_line =
        "4242 (fc (worker) 1) S 1 4242 4242 0 -1 4194304 10 0 0 0 1 2 0 0 20 0 1 0 987654 100 10";
    let parsed = parse_proc_stat(stat_line).unwrap();
    assert_eq!(parsed.state, 'S');
    assert_eq!(parsed.start_time_ticks, 987_654);

    // PID 0, PID 1, and self PID must never be considered verifiable VMM targets.
    assert!(!is_verified_alive(0, 1).unwrap());
    assert!(!is_verified_alive(1, 1).unwrap());
    assert!(!is_verified_alive(std::process::id(), 1).unwrap());

    // Spawn a real benign sleep child to test verified liveness and clean stop.
    let mut child = tokio::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let start_ticks = capture_start_time_ticks(pid).unwrap();
    assert!(is_verified_alive(pid, start_ticks).unwrap());
    // Recycled PID mismatch must return false.
    assert!(!is_verified_alive(pid, start_ticks.wrapping_add(1)).unwrap());

    stop_verified_vmm(pid, start_ticks, None).await.unwrap();
    let _ = child.wait().await;
    assert!(!is_verified_alive(pid, start_ticks).unwrap());
}

#[tokio::test]
async fn firecracker_api_client_communicates_over_unix_socket() {
    let dir = short_tempdir();
    let socket_path = dir.path().join("api.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();
    let recorded: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_server = Arc::clone(&recorded);

    let server_task = tokio::spawn(async move {
        for _ in 0..6 {
            let (stream, _) = listener.accept().await.unwrap();
            let rec = Arc::clone(&recorded_server);
            tokio::spawn(async move {
                let svc = service_fn(move |req: http::Request<hyper::body::Incoming>| {
                    let rec = Arc::clone(&rec);
                    async move {
                        let path = req.uri().path().to_owned();
                        let bytes = req.into_body().collect().await.unwrap().to_bytes();
                        let body: Value = serde_json::from_slice(&bytes).unwrap();
                        rec.lock().unwrap().push((path, body));
                        Ok::<_, hyper::Error>(
                            Response::builder()
                                .status(StatusCode::NO_CONTENT)
                                .body(Full::new(Bytes::new()))
                                .unwrap(),
                        )
                    }
                });
                let _ = server_http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    let client = FirecrackerApiClient::new(&socket_path);
    client.put_machine_config(2, 1024).await.unwrap();
    client
        .put_boot_source(
            "/resources/kernel",
            "console=ttyS0 init=/gatehouse-worker-init",
        )
        .await
        .unwrap();
    client
        .put_drive("rootfs", "/resources/rootfs.ext4", true, false)
        .await
        .unwrap();
    client
        .put_drive("seed", "/resources/seed.ext4", false, true)
        .await
        .unwrap();
    client
        .put_network_interface("eth0", "mfc01020304", "02:aa:bb:cc:dd:ee")
        .await
        .unwrap();
    client.start_instance().await.unwrap();
    server_task.await.unwrap();

    let calls = recorded.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0].0, "/machine-config");
    assert_eq!(calls[0].1["smt"], false);
    assert_eq!(calls[0].1["track_dirty_pages"], false);
    assert_eq!(calls[1].0, "/boot-source");
    assert_eq!(calls[2].0, "/drives/rootfs");
    assert_eq!(calls[3].0, "/drives/seed");
    assert_eq!(calls[3].1["is_read_only"], true);
    assert_eq!(calls[4].0, "/network-interfaces/eth0");
    assert_eq!(calls[5].0, "/actions");
    assert_eq!(calls[5].1["action_type"], "InstanceStart");
}

#[tokio::test]
async fn list_managed_and_idempotent_destroy_verify_ownership_and_paths() {
    let dir = short_tempdir();
    let state_dir = fs::canonicalize(dir.path()).unwrap().join("state");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let mock_ip = dir.path().join("mock-ip");
    write_exec(&mock_ip, "#!/bin/sh\nexit 0\n");

    let mut cfg = base_oci_config(state_dir.clone());
    cfg.ip_helper_bin = Some(mock_ip);
    cfg.ensure_state_dir().await.unwrap();

    let id_lease = Uuid::now_v7();
    let id_direct_dir = Uuid::now_v7();
    let id_jailed_dir = Uuid::now_v7();

    let layout_lease = VmLayout::resolve(&cfg, id_lease);
    layout_lease.create_dirs().unwrap();
    let meta = LeaseMetadata {
        compute_id: id_lease,
        tap_name: "mfc12345678".to_owned(),
        guest_ip: None,
        artifact_dir: layout_lease.artifact_dir.clone(),
        api_socket: layout_lease.api_socket_host.clone(),
        jailed: false,
        pid: None,
        start_time_ticks: None,
    };
    write_lease_create_new(&lease_file_path(&state_dir, id_lease), &meta).unwrap();

    fs::create_dir(state_dir.join(Bootstrap::machine_name(id_direct_dir))).unwrap();
    let jailed_parent = state_dir.join("j").join("firecracker");
    fs::create_dir_all(jailed_parent.join(Bootstrap::machine_name(id_jailed_dir))).unwrap();
    fs::create_dir(state_dir.join("not-a-mochiba-dir")).unwrap();
    fs::write(leases_dir(&state_dir).join("random.json"), b"{}").unwrap();

    let managed = cfg.list_managed().await.unwrap();
    assert_eq!(managed.len(), 3);
    assert!(managed.contains(&id_lease));
    assert!(managed.contains(&id_direct_dir));
    assert!(managed.contains(&id_jailed_dir));

    // Destroy removes artifact dir & lease file cleanly and is idempotent.
    cfg.destroy(id_lease).await.unwrap();
    assert!(!layout_lease.artifact_dir.exists());
    assert!(!lease_file_path(&state_dir, id_lease).exists());
    cfg.destroy(id_lease).await.unwrap();

    // Tampered compute_id inside lease file must be refused with Conflict.
    let tampered_id = Uuid::now_v7();
    let tampered_meta = LeaseMetadata {
        compute_id: Uuid::now_v7(),
        tap_name: "mfcdeadbeef".to_owned(),
        guest_ip: None,
        artifact_dir: state_dir.join(Bootstrap::machine_name(tampered_id)),
        api_socket: state_dir.join("api.sock"),
        jailed: false,
        pid: None,
        start_time_ticks: None,
    };
    write_lease_create_new(&lease_file_path(&state_dir, tampered_id), &tampered_meta).unwrap();
    assert!(matches!(
        cfg.destroy(tampered_id).await,
        Err(DeployError::Conflict)
    ));

    // Tampered artifact_dir outside state_dir must be refused with Invalid.
    let escape_id = Uuid::now_v7();
    let escape_meta = LeaseMetadata {
        compute_id: escape_id,
        tap_name: "mfcdeadbeef".to_owned(),
        guest_ip: None,
        artifact_dir: PathBuf::from("/tmp/outside-state-dir"),
        api_socket: state_dir.join("api.sock"),
        jailed: false,
        pid: None,
        start_time_ticks: None,
    };
    write_lease_create_new(&lease_file_path(&state_dir, escape_id), &escape_meta).unwrap();
    assert!(matches!(
        cfg.destroy(escape_id).await,
        Err(DeployError::Invalid)
    ));
}

#[tokio::test]
async fn ensure_under_state_dir_rejects_symlink_ancestors_and_corrupt_lease_does_not_dos_ip_alloc()
{
    let dir = short_tempdir();
    let state_dir = fs::canonicalize(dir.path()).unwrap().join("state");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    // Symlink intermediate directory under state_dir must be rejected.
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, state_dir.join("link-parent")).unwrap();
    assert!(matches!(
        ensure_under_state_dir(&state_dir, &state_dir.join("link-parent/child")),
        Err(DeployError::Invalid)
    ));

    // Corrupt lease file in leases/ must not prevent static IPv4 allocation for valid leases.
    let cfg = base_byo_config(state_dir.clone());
    cfg.ensure_state_dir().await.unwrap();
    let corrupt_id = Uuid::now_v7();
    fs::write(lease_file_path(&state_dir, corrupt_id), b"{not valid json").unwrap();

    let id = Uuid::now_v7();
    let layout = VmLayout::resolve(&cfg, id);
    let lease = cfg.reserve_lease(id, &layout, "mfc12345678").await.unwrap();
    assert_eq!(lease.guest_ip, Some(Ipv4Addr::new(172, 30, 0, 2)));
}

fn spawn_mock_firecracker_api(
    socket_path: PathBuf,
    fail_on_actions: bool,
) -> tokio::task::JoinHandle<Vec<String>> {
    tokio::spawn(async move {
        let parent = socket_path.parent().unwrap();
        while !parent.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let listener = UnixListener::bind(&socket_path).unwrap();
        let paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        // Handle up to 7 requests (6 during provision + optional SendCtrlAltDel on destroy).
        for _ in 0..7 {
            let Ok(Ok((stream, _))) =
                tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept()).await
            else {
                break;
            };
            let svc_paths = Arc::clone(&paths);
            let svc = service_fn(move |req: http::Request<hyper::body::Incoming>| {
                let paths = Arc::clone(&svc_paths);
                async move {
                    let path = req.uri().path().to_owned();
                    let _ = req.into_body().collect().await;
                    paths.lock().unwrap().push(path.clone());
                    let status = if fail_on_actions && path == "/actions" {
                        StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        StatusCode::NO_CONTENT
                    };
                    Ok::<_, hyper::Error>(
                        Response::builder()
                            .status(status)
                            .body(Full::new(Bytes::new()))
                            .unwrap(),
                    )
                }
            });
            let _ = server_http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .await;
            if fail_on_actions
                && paths
                    .lock()
                    .unwrap()
                    .last()
                    .is_some_and(|p| p == "/actions")
            {
                break;
            }
        }
        let recorded = paths.lock().unwrap().clone();
        drop(paths);
        recorded
    })
}

#[tokio::test]
async fn provision_e2e_and_failure_and_cancellation_rollbacks_clean_up_vmm_and_state() {
    let dir = short_tempdir();
    let root = fs::canonicalize(dir.path()).unwrap();
    let state_dir = root.join("state");
    fs::create_dir(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let kernel = root.join("vmlinux");
    let rootfs = root.join("rootfs.ext4");
    fs::write(&kernel, b"fake-kernel").unwrap();
    fs::write(&rootfs, b"fake-rootfs").unwrap();
    let kernel_sha = hex::encode(Sha256::digest(b"fake-kernel"));
    let rootfs_sha = hex::encode(Sha256::digest(b"fake-rootfs"));

    let ip_log = root.join("ip.log");
    let mock_ip = root.join("mock-ip");
    write_exec(
        &mock_ip,
        &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", ip_log.display()),
    );
    let mock_mkfs = root.join("mock-mkfs");
    write_exec(
        &mock_mkfs,
        "#!/bin/sh\nDEST=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -d|-L|-m|-E) shift 2 ;;\n    -q|-F) shift ;;\n    *) if [ -z \"$DEST\" ]; then DEST=\"$1\"; fi; shift ;;\n  esac\ndone\nprintf 'SEED' > \"$DEST\"\n",
    );
    let mock_fc = root.join("mock-firecracker");
    write_exec(&mock_fc, "#!/bin/sh\nexec /bin/sleep 60\n");

    let mut cfg = base_byo_config(state_dir.clone());
    cfg.firecracker_bin = mock_fc;
    cfg.kernel_image_path = kernel;
    cfg.kernel_image_sha256 = Some(kernel_sha);
    cfg.rootfs_image_path = Some(rootfs);
    cfg.rootfs_image_sha256 = Some(rootfs_sha);
    cfg.ip_helper_bin = Some(mock_ip);
    cfg.mkfs_ext4_bin = Some(mock_mkfs);

    // 1. Happy path: provision() starts VMM, persists PID+ticks, configures API, then destroy() stops it.
    let ok_id = Uuid::now_v7();
    let ok_layout = VmLayout::resolve(&cfg, ok_id);
    let api_task = spawn_mock_firecracker_api(ok_layout.api_socket_host.clone(), false);

    cfg.provision(ok_id, &sample_bootstrap()).await.unwrap();
    let lease = read_lease(&lease_file_path(&state_dir, ok_id))
        .unwrap()
        .unwrap();
    let pid = lease.pid.expect("pid must be recorded");
    let start_ticks = lease
        .start_time_ticks
        .expect("start_ticks must be recorded");
    assert!(is_verified_alive(pid, start_ticks).unwrap());

    cfg.destroy(ok_id).await.unwrap();
    assert!(!is_verified_alive(pid, start_ticks).unwrap());
    assert!(!ok_layout.artifact_dir.exists());
    assert!(!lease_file_path(&state_dir, ok_id).exists());
    let recorded = api_task.await.unwrap();
    assert!(recorded.contains(&"/actions".to_owned()));

    // 2. API failure rollback: /actions returns 500 -> child killed, TAP released, state cleaned.
    let fail_id = Uuid::now_v7();
    let fail_layout = VmLayout::resolve(&cfg, fail_id);
    let fail_api = spawn_mock_firecracker_api(fail_layout.api_socket_host.clone(), true);

    assert!(matches!(
        cfg.provision(fail_id, &sample_bootstrap()).await,
        Err(DeployError::Unavailable)
    ));
    let _ = fail_api.await.unwrap();
    assert!(!fail_layout.artifact_dir.exists());
    assert!(!lease_file_path(&state_dir, fail_id).exists());
    let log = fs::read_to_string(&ip_log).unwrap();
    let fail_tap = TapManager::from_config(&cfg).derive(fail_id).host_dev_name;
    assert!(log.contains(&format!("link del dev {fail_tap}")));

    // 3. Async cancellation rollback: Drop guard kills spawned child and cleans state.
    let cancel_id = Uuid::now_v7();
    let cancel_layout = VmLayout::resolve(&cfg, cancel_id);
    let cancel_lease = lease_file_path(&state_dir, cancel_id);
    let bootstrap = sample_bootstrap();
    let (vmm_pid, vmm_ticks) = {
        let cancel_fut = cfg.provision(cancel_id, &bootstrap);
        tokio::pin!(cancel_fut);
        let mut captured = None;
        let wait_for_spawn = async {
            loop {
                if let Ok(Some(meta)) = read_lease(&cancel_lease)
                    && let (Some(p), Some(t)) = (meta.pid, meta.start_time_ticks)
                {
                    captured = Some((p, t));
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            }
        };
        tokio::select! {
            _ = &mut cancel_fut => panic!("provision without socket listener should not complete"),
            () = wait_for_spawn => {}
        }
        let pair = captured.unwrap();
        assert!(is_verified_alive(pair.0, pair.1).unwrap());
        pair
    };

    // Allow brief time for SIGKILL and spawned TAP release to settle.
    for _ in 0..40 {
        if !is_verified_alive(vmm_pid, vmm_ticks).unwrap() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!is_verified_alive(vmm_pid, vmm_ticks).unwrap());
    assert!(!cancel_layout.artifact_dir.exists());
    assert!(!cancel_lease.exists());
}
