use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use gatehouse_wire::{HarnessKind, RuntimeCapability};
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use orch_network::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus, NetworkEnforcer};
use orch_runtime::{
    BackendKind, ExecutionBackend, HarnessAuthFile, LaunchSpec, Mount, NetworkIsolationSpec,
    NetworkPolicy, PersistedRuntimeIdentity, ProcessInspection, ProcessSignal, PtySpec,
    PublishedPort, ResourceLimits, RuntimeError, RuntimeIdentity, RuntimeProcessId,
    RuntimeReconcileOutcome, SecretString, StagedWorkspaceInput,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

fn short_tempdir() -> TempDir {
    // Keep Unix socket paths under Linux's 108-byte SUN_LEN when CI sets a long TMPDIR.
    if std::env::temp_dir().as_os_str().len() > 24
        && let Ok(dir) = tempfile::Builder::new().prefix("m-").tempdir_in("/tmp")
    {
        return dir;
    }
    tempfile::Builder::new().prefix("m-").tempdir().unwrap()
}
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::process::Command;

use crate::api::FirecrackerApiClient;
use crate::backend::vmm::{SpawnedVmm, VmmLauncher};
use crate::cid::CidAllocator;
use crate::config::{
    BootSourceConfig, FirecrackerBackendConfig, JailerConfig, TapNetworkConfig, VsockConfig,
};
use crate::jail::{SessionLayout, cleanup_artifact_dir};
use crate::reconcile::capture_start_time_ticks;
use crate::rootfs::{
    OciImageUnpacker, SystemOciImageUnpacker, WorkspaceDriveBuilder, create_sparse_drive,
    resolve_work_root, write_oci_init_script,
};
use crate::tap::{SystemTapManager, TapAllocation, TapManager};
use crate::vsock::{SupervisorClient, SupervisorEvent, SupervisorRequest, SupervisorSignal};
use crate::{FirecrackerBackend, VmmCommand};

const PINNED_IMAGE: &str = "registry.example/gatehouse-agent@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Debug, Clone)]
struct RecordedApiCall {
    method: String,
    path: String,
    body: Value,
}

#[derive(Default)]
struct MockServerState {
    calls: StdMutex<Vec<RecordedApiCall>>,
    commands: StdMutex<Vec<VmmCommand>>,
    exec_requests: StdMutex<Vec<SupervisorRequest>>,
    received_signals: StdMutex<Vec<SupervisorSignal>>,
    fail_instance_start: bool,
    reject_vsock_attempts: AtomicUsize,
    disconnect_without_exit: bool,
    instance_state: StdMutex<String>,
}

struct MockVmmLauncher {
    state: Arc<MockServerState>,
    vsock_port: u32,
}

#[async_trait]
impl VmmLauncher for MockVmmLauncher {
    async fn launch(
        &self,
        command: &VmmCommand,
        layout: &SessionLayout,
        _ready_timeout: Duration,
    ) -> Result<SpawnedVmm, RuntimeError> {
        self.state.commands.lock().unwrap().push(command.clone());
        *self.state.instance_state.lock().unwrap() = "Not started".to_owned();

        let api_listener = UnixListener::bind(&layout.api_socket_host)
            .map_err(|error| RuntimeError::io("bind mock Firecracker API socket", error))?;
        spawn_mock_api_server(
            api_listener,
            Arc::clone(&self.state),
            layout.vsock_uds_host.clone(),
            self.vsock_port,
        );

        let child = Command::new("sleep")
            .arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| RuntimeError::io("spawn mock VMM sleep process", error))?;
        let pid = child.id().expect("mock child PID");
        let start_time_ticks = capture_start_time_ticks(pid);
        Ok(SpawnedVmm {
            child,
            pid,
            start_time_ticks,
        })
    }
}

fn spawn_mock_api_server(
    api_listener: UnixListener,
    state_for_api: Arc<MockServerState>,
    vsock_host: PathBuf,
    vsock_port: u32,
) {
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = api_listener.accept().await else {
                break;
            };
            let state = Arc::clone(&state_for_api);
            let vsock_path = vsock_host.clone();
            tokio::spawn(async move {
                let service = service_fn(move |req: Request<Incoming>| {
                    let state = Arc::clone(&state);
                    let vsock_path = vsock_path.clone();
                    async move { handle_mock_api_request(req, state, vsock_path, vsock_port).await }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
}

async fn handle_mock_api_request(
    req: Request<Incoming>,
    state: Arc<MockServerState>,
    vsock_path: PathBuf,
    vsock_port: u32,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    let method = req.method().as_str().to_owned();
    let path = req.uri().path().to_owned();
    let bytes = req
        .into_body()
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .unwrap_or_default();
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    state.calls.lock().unwrap().push(RecordedApiCall {
        method: method.clone(),
        path: path.clone(),
        body: body.clone(),
    });

    if method == "GET" && path == "/" {
        let current = state.instance_state.lock().unwrap().clone();
        let payload = json!({
            "id": "mock-fc",
            "state": current,
            "vmm_version": "1.10.0-mock"
        });
        return Ok(Response::builder()
            .status(StatusCode::OK)
            .body(Full::new(Bytes::from(payload.to_string())))
            .unwrap());
    }

    if method == "PUT"
        && path == "/actions"
        && body.get("action_type").and_then(Value::as_str) == Some("InstanceStart")
    {
        if state.fail_instance_start {
            let err = json!({"fault_message": "mock boot failure"});
            return Ok(Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Full::new(Bytes::from(err.to_string())))
                .unwrap());
        }
        *state.instance_state.lock().unwrap() = "Running".to_owned();
        spawn_mock_vsock_supervisor(vsock_path, vsock_port, Arc::clone(&state));
    }

    Ok(Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(Full::new(Bytes::new()))
        .unwrap())
}

fn spawn_mock_vsock_supervisor(
    vsock_path: PathBuf,
    expected_port: u32,
    state: Arc<MockServerState>,
) {
    tokio::spawn(async move {
        let Ok(listener) = UnixListener::bind(&vsock_path) else {
            return;
        };
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut handshake = String::new();
            if reader.read_line(&mut handshake).await.is_err() {
                continue;
            }
            if state.reject_vsock_attempts.load(Ordering::SeqCst) > 0 {
                state.reject_vsock_attempts.fetch_sub(1, Ordering::SeqCst);
                // Simulate Firecracker closing UDS with EOF before guest supervisor binds port.
                drop(write_half);
                continue;
            }
            if handshake.trim() == format!("CONNECT {expected_port}") {
                let _ = write_half.write_all(b"OK 42424\n").await;
                let state_clone = Arc::clone(&state);
                tokio::spawn(async move {
                    serve_mock_supervisor_session(reader, write_half, state_clone).await;
                });
                continue;
            }
            if handshake.trim() == "CONNECT 5201" {
                let _ = write_half.write_all(b"OK 42425\n").await;
                tokio::spawn(async move {
                    serve_mock_port_forward(reader, write_half).await;
                });
                continue;
            }
            let _ = write_half.write_all(b"ERR invalid port\n").await;
        }
    });
}

async fn serve_mock_port_forward(
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
) {
    let mut line = String::new();
    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
        return;
    }
    let _ = write_half.write_all(b"{\"ok\":true}\n").await;
    let _ = write_half.flush().await;
    let mut req_buf = [0u8; 512];
    let _ = reader.read(&mut req_buf).await;
    let _ = write_half
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
        .await;
    let _ = write_half.shutdown().await;
}

#[allow(clippy::too_many_lines)]
async fn serve_mock_supervisor_session(
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
    state: Arc<MockServerState>,
) {
    let mut line = String::new();
    while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
        let req: SupervisorRequest = match serde_json::from_str(&line) {
            Ok(req) => req,
            Err(_) => break,
        };
        line.clear();
        match req {
            exec @ SupervisorRequest::Exec { .. } => {
                state.exec_requests.lock().unwrap().push(exec);
                if state.disconnect_without_exit {
                    break;
                }
                send_event(
                    &mut write_half,
                    &SupervisorEvent::Stdout {
                        data: b"guest-ready\n".to_vec(),
                    },
                )
                .await;
                send_event(
                    &mut write_half,
                    &SupervisorEvent::Stderr {
                        data: b"guest-diag\n".to_vec(),
                    },
                )
                .await;
            }
            SupervisorRequest::Stdin { data } => {
                send_event(&mut write_half, &SupervisorEvent::Stdout { data }).await;
            }
            SupervisorRequest::CloseStdin => {
                send_event(
                    &mut write_half,
                    &SupervisorEvent::Stdout {
                        data: b"final-stdout\n".to_vec(),
                    },
                )
                .await;
                send_event(
                    &mut write_half,
                    &SupervisorEvent::Stderr {
                        data: b"final-stderr\n".to_vec(),
                    },
                )
                .await;
                send_event(
                    &mut write_half,
                    &SupervisorEvent::Exited {
                        code: Some(0),
                        signal: None,
                    },
                )
                .await;
                break;
            }
            SupervisorRequest::Signal { signal } => {
                state.received_signals.lock().unwrap().push(signal);
                if matches!(signal, SupervisorSignal::Terminate | SupervisorSignal::Kill) {
                    send_event(
                        &mut write_half,
                        &SupervisorEvent::Exited {
                            code: None,
                            signal: Some(15),
                        },
                    )
                    .await;
                    break;
                }
            }
            SupervisorRequest::PtyOpen { pty_id, .. } => {
                send_event(&mut write_half, &SupervisorEvent::PtyOpened { pty_id }).await;
            }
            SupervisorRequest::PtyInput {
                pty_id,
                data_base64,
            } => {
                send_event(
                    &mut write_half,
                    &SupervisorEvent::PtyOutput {
                        pty_id,
                        data_base64,
                    },
                )
                .await;
            }
            SupervisorRequest::PtyResize { .. } | SupervisorRequest::PtySignal { .. } => {}
            SupervisorRequest::PtyClose { pty_id } => {
                send_event(
                    &mut write_half,
                    &SupervisorEvent::PtyClosed {
                        pty_id,
                        code: Some(0),
                        signal: None,
                    },
                )
                .await;
            }
        }
    }
}

async fn send_event(writer: &mut tokio::net::unix::OwnedWriteHalf, event: &SupervisorEvent) {
    let mut bytes = serde_json::to_vec(event).unwrap();
    bytes.push(b'\n');
    let _ = writer.write_all(&bytes).await;
    let _ = writer.flush().await;
}

#[derive(Default)]
struct MockOciUnpacker {
    calls: StdMutex<Vec<(String, PathBuf, u64)>>,
}

#[async_trait]
impl OciImageUnpacker for MockOciUnpacker {
    async fn unpack_to_ext4(
        &self,
        image_ref: &str,
        destination: &Path,
        size_mib: u64,
    ) -> Result<(), RuntimeError> {
        self.calls.lock().unwrap().push((
            image_ref.to_owned(),
            destination.to_path_buf(),
            size_mib,
        ));
        fs::write(destination, format!("ext4-from-{image_ref}"))
            .map_err(|error| RuntimeError::io("write mock OCI ext4 rootfs", error))?;
        fs::set_permissions(destination, fs::Permissions::from_mode(0o600))
            .map_err(|error| RuntimeError::io("protect mock OCI ext4 rootfs", error))?;
        Ok(())
    }
}

#[derive(Default)]
struct MockTapManager {
    allocated: StdMutex<Vec<String>>,
    released: StdMutex<Vec<String>>,
}

#[async_trait]
impl TapManager for MockTapManager {
    async fn allocate(&self, vm_id: &str) -> Result<TapAllocation, RuntimeError> {
        let name = format!("ghfc{}", &vm_id[vm_id.len().saturating_sub(8)..]);
        self.allocated.lock().unwrap().push(name.clone());
        Ok(TapAllocation {
            iface_id: "eth0".to_owned(),
            host_dev_name: name,
            guest_mac: "02:aa:bb:cc:dd:ee".to_owned(),
        })
    }

    async fn release(&self, host_dev_name: &str) -> Result<(), RuntimeError> {
        self.released.lock().unwrap().push(host_dev_name.to_owned());
        Ok(())
    }
}

fn write_fixture_file(dir: &Path, name: &str, bytes: &[u8]) -> (PathBuf, String) {
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    let digest = hex::encode(Sha256::digest(bytes));
    (path, digest)
}

fn base_byo_config(dir: &TempDir) -> (FirecrackerBackendConfig, PathBuf) {
    let (kernel, kernel_sha) = write_fixture_file(dir.path(), "vmlinux", b"fake-linux-kernel");
    let (rootfs, rootfs_sha) = write_fixture_file(
        dir.path(),
        "base-rootfs.ext4",
        b"immutable-base-rootfs-bytes",
    );
    let state_dir = dir.path().join("state");
    fs::create_dir_all(&state_dir).unwrap();
    let config = FirecrackerBackendConfig {
        firecracker_bin: PathBuf::from("/usr/bin/firecracker"),
        jailer: None,
        state_dir,
        kernel_image_path: kernel,
        kernel_image_sha256: Some(kernel_sha),
        boot_args: "console=ttyS0 reboot=k panic=1 pci=off".to_owned(),
        boot_source: BootSourceConfig::ByoDrive {
            rootfs_image_path: rootfs.clone(),
            rootfs_image_sha256: Some(rootfs_sha),
        },
        mkfs_ext4_bin: PathBuf::from("mkfs.ext4"),
        vcpu_count: 4,
        memory_mib: 2_048,
        rootfs_size_mib: 128,
        scratch_size_mib: Some(16),
        workspace_size_mib: 128,
        vsock: VsockConfig {
            cid_min: 100,
            cid_max: 110,
            supervisor_port: 5_200,
            port_forward_port: 5_201,
        },
        network: Some(TapNetworkConfig {
            tap_prefix: "ghfc".to_owned(),
            ip_helper_bin: "ip".to_owned(),
        }),
        is_network_isolation_enabled: false,
        is_guest_pty_enabled: true,
        is_port_forward_enabled: true,
        is_root_allowed: false,
        shutdown_grace: Duration::from_millis(250),
        socket_ready_timeout: Duration::from_secs(3),
    };
    (config, rootfs)
}

fn base_oci_config(dir: &TempDir) -> FirecrackerBackendConfig {
    let (kernel, kernel_sha) = write_fixture_file(dir.path(), "vmlinux", b"fake-linux-kernel");
    let state_dir = dir.path().join("state");
    fs::create_dir_all(&state_dir).unwrap();
    FirecrackerBackendConfig {
        firecracker_bin: PathBuf::from("/usr/bin/firecracker"),
        jailer: None,
        state_dir,
        kernel_image_path: kernel,
        kernel_image_sha256: Some(kernel_sha),
        boot_args: "console=ttyS0 reboot=k panic=1 pci=off".to_owned(),
        boot_source: BootSourceConfig::OciImage {
            default_image: Some(PINNED_IMAGE.to_owned()),
            image_puller_bin: "podman".to_owned(),
            mkfs_ext4_bin: "mkfs.ext4".to_owned(),
        },
        mkfs_ext4_bin: PathBuf::from("mkfs.ext4"),
        vcpu_count: 2,
        memory_mib: 1_024,
        rootfs_size_mib: 256,
        scratch_size_mib: None,
        workspace_size_mib: 128,
        vsock: VsockConfig {
            cid_min: 200,
            cid_max: 205,
            supervisor_port: 5_200,
            port_forward_port: 5_201,
        },
        network: None,
        is_network_isolation_enabled: false,
        is_guest_pty_enabled: false,
        is_port_forward_enabled: false,
        is_root_allowed: false,
        shutdown_grace: Duration::from_millis(250),
        socket_ready_timeout: Duration::from_secs(3),
    }
}

fn non_root_spec(executable: &str, network: NetworkPolicy) -> LaunchSpec {
    let mut spec = LaunchSpec::new(executable, "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: Vec::new(),
    };
    spec.network = network;
    spec
}

#[tokio::test]
async fn byo_drive_lifecycle_clones_rootfs_streams_concurrently_and_cleans_up() {
    let dir = short_tempdir();
    let (config, base_rootfs) = base_byo_config(&dir);
    let server_state = Arc::new(MockServerState::default());
    // Force two transient vsock EOF rejections before guest supervisor accepts CONNECT.
    server_state
        .reject_vsock_attempts
        .store(2, Ordering::SeqCst);
    let tap_manager = Arc::new(MockTapManager::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_tap_manager(Arc::clone(&tap_manager) as Arc<dyn TapManager>)
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));

    let mut spec = non_root_spec("/usr/bin/codex", NetworkPolicy::Outbound);
    spec.arguments = vec!["--version".to_owned()];
    spec.environment
        .insert_secret("API_TOKEN", "super-secret-value")
        .unwrap();
    spec.resource_limits = ResourceLimits {
        memory_bytes: Some(512 * 1024 * 1024),
        cpu_cores: Some(2.0),
        pids: None,
    };

    let process = backend.spawn(spec).await.unwrap();
    assert_eq!(backend.kind(), BackendKind::Firecracker);
    assert_eq!(backend.active_cid_count(), 1);
    assert_eq!(server_state.reject_vsock_attempts.load(Ordering::SeqCst), 0);
    assert_byo_boot_calls_and_rootfs_isolation(&server_state, &base_rootfs);
    assert_eq!(
        backend.inspect(process.id()).await.unwrap(),
        ProcessInspection::Running
    );

    // Concurrently drain stdout, stderr, and wait while writing stdin and closing it.
    let stdout_fut = async {
        let mut out = Vec::new();
        while let Some(chunk) = process.read_stdout().await.unwrap() {
            out.extend_from_slice(&chunk);
        }
        out
    };
    let stderr_fut = async {
        let mut err = Vec::new();
        while let Some(chunk) = process.read_stderr().await.unwrap() {
            err.extend_from_slice(&chunk);
        }
        err
    };
    let drive_fut = async {
        process.write_stdin(b"ping\n").await.unwrap();
        process.signal(ProcessSignal::Interrupt).await.unwrap();
        process.close_stdin().await.unwrap();
        process.wait().await.unwrap()
    };
    let (stdout, stderr, exit) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(stdout_fut, stderr_fut, drive_fut)
    })
    .await
    .expect("concurrent stdio/wait must not deadlock");
    assert!(exit.is_success);
    assert_eq!(stdout, b"guest-ready\nping\nfinal-stdout\n");
    assert_eq!(stderr, b"guest-diag\nfinal-stderr\n");

    let identity = process.persisted_identity();
    identity.ensure_valid().unwrap();
    let (artifact_dir, tap_name) = match &identity {
        PersistedRuntimeIdentity::FirecrackerVm {
            artifact_dir,
            tap_name,
            ..
        } => (PathBuf::from(artifact_dir), tap_name.clone()),
        other => panic!("unexpected persisted identity: {other:?}"),
    };
    assert!(tap_name.is_some());
    assert!(artifact_dir.exists());

    // Drop caller's Arc<dyn RunningProcess> BEFORE destroy() to verify strong backend cleanup.
    let process_id = process.id().clone();
    drop(process);
    backend.destroy(&process_id).await.unwrap();
    assert_eq!(backend.active_cid_count(), 0);
    assert!(!artifact_dir.exists());
    assert_eq!(
        tap_manager.allocated.lock().unwrap().as_slice(),
        tap_manager.released.lock().unwrap().as_slice()
    );
    assert_eq!(
        backend.inspect(&process_id).await.unwrap(),
        ProcessInspection::Missing
    );
}

fn assert_byo_boot_calls_and_rootfs_isolation(server_state: &MockServerState, base_rootfs: &Path) {
    let calls = server_state.calls.lock().unwrap().clone();
    assert!(calls.iter().all(|c| c.method == "PUT"));
    let paths: Vec<_> = calls.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/machine-config",
            "/boot-source",
            "/drives/rootfs",
            "/drives/scratch",
            "/vsock",
            "/network-interfaces/eth0",
            "/actions",
        ]
    );
    assert_eq!(calls[0].body["vcpu_count"], json!(2));
    assert_eq!(calls[0].body["mem_size_mib"], json!(512));
    assert_eq!(calls[4].body["guest_cid"], json!(100));
    assert_eq!(calls[5].body["guest_mac"], json!("02:aa:bb:cc:dd:ee"));
    assert_eq!(calls[6].body["action_type"], json!("InstanceStart"));
    assert!(
        !calls[1].body["boot_args"]
            .as_str()
            .unwrap()
            .contains("super-secret-value")
    );
    let session_rootfs = PathBuf::from(calls[2].body["path_on_host"].as_str().unwrap());
    assert_ne!(session_rootfs, base_rootfs);
    assert_eq!(
        fs::metadata(&session_rootfs).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&session_rootfs, b"mutated-in-session").unwrap();
    assert_eq!(
        fs::read(base_rootfs).unwrap(),
        b"immutable-base-rootfs-bytes"
    );
}

#[tokio::test]
async fn wait_and_kill_do_not_deadlock_when_supervisor_disconnects() {
    let dir = short_tempdir();
    let config = base_oci_config(&dir);
    let server_state = Arc::new(MockServerState {
        disconnect_without_exit: true,
        ..Default::default()
    });
    let unpacker = Arc::new(MockOciUnpacker::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_oci_unpacker(unpacker)
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));

    let process = backend
        .spawn(non_root_spec("/usr/bin/claude", NetworkPolicy::None))
        .await
        .unwrap();
    let wait_task = {
        let process = Arc::clone(&process);
        tokio::spawn(async move { process.wait().await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    process.signal(ProcessSignal::Kill).await.unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(3), wait_task)
        .await
        .expect("wait() must not deadlock against signal(Kill)")
        .unwrap()
        .unwrap();
    assert!(!exit.is_success);
    backend.destroy(process.id()).await.unwrap();
}

#[tokio::test]
async fn oci_image_mode_unpacks_pinned_image_and_boots_with_init() {
    let dir = short_tempdir();
    let config = base_oci_config(&dir);
    let server_state = Arc::new(MockServerState::default());
    let unpacker = Arc::new(MockOciUnpacker::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_oci_unpacker(Arc::clone(&unpacker) as Arc<dyn OciImageUnpacker>)
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));

    let mut spec = non_root_spec("/usr/bin/claude", NetworkPolicy::None);
    spec.container_image = Some(PINNED_IMAGE.to_owned());

    let process = backend.spawn(spec).await.unwrap();
    let unpack_calls = unpacker.calls.lock().unwrap().clone();
    assert_eq!(unpack_calls.len(), 1);
    assert_eq!(unpack_calls[0].0, PINNED_IMAGE);
    assert_eq!(unpack_calls[0].2, 256);

    let api_calls = server_state.calls.lock().unwrap().clone();
    let boot_call = api_calls.iter().find(|c| c.path == "/boot-source").unwrap();
    assert!(
        boot_call.body["boot_args"]
            .as_str()
            .unwrap()
            .contains("init=/gatehouse-init")
    );
    backend.destroy(process.id()).await.unwrap();
    assert_eq!(backend.active_cid_count(), 0);
}

#[tokio::test]
async fn partial_launch_failure_rolls_back_cid_tap_and_artifacts() {
    let dir = short_tempdir();
    let (config, _) = base_byo_config(&dir);
    let server_state = Arc::new(MockServerState {
        fail_instance_start: true,
        ..Default::default()
    });
    let tap_manager = Arc::new(MockTapManager::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_tap_manager(Arc::clone(&tap_manager) as Arc<dyn TapManager>)
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));

    let error = backend
        .spawn(non_root_spec("/usr/bin/codex", NetworkPolicy::Outbound))
        .await
        .err()
        .expect("boot must fail");
    assert!(error.to_string().contains("mock boot failure"));
    assert_eq!(backend.active_cid_count(), 0);
    assert_eq!(tap_manager.allocated.lock().unwrap().len(), 1);
    assert_eq!(tap_manager.released.lock().unwrap().len(), 1);
    assert_eq!(fs::read_dir(&config.state_dir).unwrap().count(), 0);
}

#[tokio::test]
async fn byo_digest_mismatch_fails_before_launching_vmm() {
    let dir = short_tempdir();
    let (mut config, _) = base_byo_config(&dir);
    config.kernel_image_sha256 = Some("0".repeat(64));
    let server_state = Arc::new(MockServerState::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));

    let error = backend
        .spawn(non_root_spec("/usr/bin/codex", NetworkPolicy::None))
        .await
        .err()
        .expect("digest mismatch");
    assert!(error.to_string().contains("sha256 digest mismatch"));
    assert!(server_state.commands.lock().unwrap().is_empty());
    assert_eq!(backend.active_cid_count(), 0);
}

#[test]
fn capability_and_launch_policy_enforcement_fails_closed() {
    let dir = short_tempdir();
    let backend = FirecrackerBackend::new(base_oci_config(&dir)).unwrap();
    let expected: BTreeSet<_> = [
        RuntimeCapability::ProcessExecution,
        RuntimeCapability::IndependentTermination,
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::ResourceLimits,
    ]
    .into_iter()
    .collect();
    assert_eq!(backend.capabilities(), expected);

    for unsupported in [
        RuntimeCapability::Pty,
        RuntimeCapability::SecretIsolation,
        RuntimeCapability::NetworkIsolation,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::TlsInterception,
        RuntimeCapability::ServiceTunnels,
        RuntimeCapability::DurableReattachment,
    ] {
        let mut spec = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
        spec.required_capabilities.insert(unsupported);
        assert!(matches!(
            backend.ensure_supported(&spec),
            Err(RuntimeError::Unsupported(_))
        ));
    }

    // Current identity (implicit guest root) fails when !is_root_allowed.
    let mut implicit_root = LaunchSpec::new("/usr/bin/codex", "/workspace", "/home/agent");
    implicit_root.network = NetworkPolicy::None;
    assert!(matches!(
        backend.ensure_supported(&implicit_root),
        Err(RuntimeError::Unsupported(_))
    ));

    // Supplementary groups, mounts, auth_files, PIDs limit, ports, loopback, and outbound-without-TAP all fail closed.
    let mut supp = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
    supp.identity = RuntimeIdentity::Unix {
        uid: 1000,
        gid: 1000,
        supplementary_groups: vec![1001],
    };
    let mut with_mount = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
    with_mount.mounts.push(Mount {
        source: PathBuf::from("/tmp"),
        target: PathBuf::from("/workspace"),
        is_read_only: false,
    });
    let mut with_auth = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
    with_auth.auth_files.push(HarnessAuthFile {
        harness: HarnessKind::Codex,
        content: SecretString::new(r#"{"tokens":{"access_token":"tok"}}"#),
    });
    let mut with_pids = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
    with_pids.resource_limits.pids = Some(128);
    let mut with_port = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
    with_port.published_ports.push(PublishedPort {
        name: "api".to_owned(),
        container_port: 4096,
    });
    let outbound = non_root_spec("/usr/bin/codex", NetworkPolicy::Outbound);
    let loopback = non_root_spec("/usr/bin/codex", NetworkPolicy::Loopback);
    for spec in [
        supp, with_mount, with_auth, with_pids, with_port, outbound, loopback,
    ] {
        assert!(matches!(
            backend.ensure_supported(&spec),
            Err(RuntimeError::Unsupported(_))
        ));
    }

    // BYO mode rejects OCI container_image override.
    let (byo_cfg, _) = base_byo_config(&dir);
    let byo_backend = FirecrackerBackend::new(byo_cfg).unwrap();
    let mut byo_with_oci = non_root_spec("/usr/bin/codex", NetworkPolicy::None);
    byo_with_oci.container_image = Some(PINNED_IMAGE.to_owned());
    assert!(matches!(
        byo_backend.ensure_supported(&byo_with_oci),
        Err(RuntimeError::Unsupported(_))
    ));
}

#[tokio::test]
async fn jailer_layout_command_validation_and_inspect_fallback_work() {
    let dir = short_tempdir();
    let mut config = base_oci_config(&dir);
    config.jailer = Some(JailerConfig {
        jailer_bin: PathBuf::from("/usr/bin/jailer"),
        uid: 10_001,
        gid: 10_001,
    });

    // Relative firecracker_bin rejected when jailer is enabled.
    let mut bad_rel = config.clone();
    bad_rel.firecracker_bin = PathBuf::from("firecracker");
    assert!(FirecrackerBackend::new(bad_rel).is_err());

    // Root jailer UID rejected when !is_root_allowed.
    let mut bad_root = config.clone();
    bad_root.jailer.as_mut().unwrap().uid = 0;
    assert!(FirecrackerBackend::new(bad_root).is_err());

    let vm_id = "gatehouse-fc-0123456789abcdef";
    let layout = SessionLayout::create(&config, vm_id).unwrap();
    assert_eq!(
        SessionLayout::api_socket_path_for(&config, vm_id).unwrap(),
        layout.api_socket_host
    );
    let command = layout.build_command(&config).unwrap();
    assert_eq!(command.program, PathBuf::from("/usr/bin/jailer"));
    assert_eq!(
        command.args.last().map(String::as_str),
        Some("/run/api.sock")
    );
    assert!(layout.api_socket_host.as_os_str().len() < 108);

    // Untracked jailed inspect checks jailed socket path and requires state == "Running".
    let state = Arc::new(MockServerState::default());
    *state.instance_state.lock().unwrap() = "Not started".to_owned();
    let listener = UnixListener::bind(&layout.api_socket_host).unwrap();
    spawn_mock_api_server(
        listener,
        Arc::clone(&state),
        layout.vsock_uds_host.clone(),
        5_200,
    );
    let backend = FirecrackerBackend::new(config).unwrap();
    let id = RuntimeProcessId::parse(format!("fc:{vm_id}")).unwrap();
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Missing
    );
    *state.instance_state.lock().unwrap() = "Running".to_owned();
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Running
    );
}

#[tokio::test]
async fn supervisor_redacts_debug_sanitizes_guest_error_and_api_bounds_responses() {
    let req = SupervisorRequest::Exec {
        executable: "/bin/sh".to_owned(),
        arguments: vec!["-c".to_owned(), "echo hi".to_owned()],
        environment: BTreeMap::from([("API_KEY".to_owned(), "top-secret-token".to_owned())]),
        working_directory: "/workspace".to_owned(),
        home_directory: "/home/agent".to_owned(),
        uid: Some(1000),
        gid: Some(1000),
        proxy_ca_pem: Some("-----BEGIN CERTIFICATE-----\nSECRET\n-----END CERTIFICATE-----".into()),
        has_workspace_drive: false,
    };
    let rendered = format!("{req:?}");
    assert!(!rendered.contains("top-secret-token"));
    assert!(rendered.contains("REDACTED"));

    // Guest error frame with control characters and >256 chars is truncated and sanitized.
    let dir = short_tempdir();
    let uds = dir.path().join("vsock-err.sock");
    let listener = UnixListener::bind(&uds).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        let _ = reader.read_line(&mut line).await;
        let _ = write_half.write_all(b"OK 9999\n").await;
        let noisy = format!("boom\r\n\x07{}", "x".repeat(400));
        send_event(&mut write_half, &SupervisorEvent::Error { message: noisy }).await;
    });
    let client = SupervisorClient::connect(&uds, 5_200, Duration::from_secs(2))
        .await
        .unwrap();
    let err = client.wait_exit().await.unwrap_err().to_string();
    assert!(!err.contains('\n') && !err.contains('\x07'));
    assert!(err.len() < 320);

    // FirecrackerApiClient rejects path traversal in drive_id.
    let api = FirecrackerApiClient::new(dir.path().join("unused.sock"));
    assert!(
        api.put_drive(&crate::DriveConfig {
            drive_id: "../escape".to_owned(),
            path_on_host: "/tmp/rootfs".to_owned(),
            is_root_device: true,
            is_read_only: false,
        })
        .await
        .is_err()
    );

    // TAP owner args and OCI init symlink rejection + sparse drive creation.
    let tap = SystemTapManager::new("ghfc", "ip").with_owner(10_001, 10_001);
    let args = tap.tuntap_add_args("ghfc12345678");
    assert!(args.windows(2).any(|w| w == ["user", "10001"]));
    assert!(args.windows(2).any(|w| w == ["group", "10001"]));

    let staging = dir.path().join("staging");
    fs::create_dir_all(&staging).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", staging.join("gatehouse-init")).unwrap();
    assert!(write_oci_init_script(&staging).is_err());

    let sparse = dir.path().join("sparse.img");
    create_sparse_drive(&sparse, 1).await.unwrap();
    assert_eq!(fs::metadata(&sparse).unwrap().len(), 1024 * 1024);

    // cleanup_artifact_dir rejects traversal components.
    assert!(cleanup_artifact_dir(dir.path(), &dir.path().join("a/../../escape")).is_err());
}

#[test]
fn cid_allocator_enforces_range_exhaustion_and_reuse() {
    assert!(CidAllocator::new(2, 10).is_err());
    assert!(CidAllocator::new(20, 10).is_err());
    let alloc = CidAllocator::new(100, 101).unwrap();
    assert_eq!(
        (alloc.allocate().unwrap(), alloc.allocate().unwrap()),
        (100, 101)
    );
    assert!(alloc.allocate().is_err());
    alloc.release(100);
    assert_eq!(alloc.allocate().unwrap(), 100);
}

#[tokio::test]
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_lines)]
async fn reconcile_validates_binding_and_cleans_orphans_and_recycled_taps() {
    let dir = short_tempdir();
    let config = base_oci_config(&dir);
    let tap_manager = Arc::new(MockTapManager::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_tap_manager(Arc::clone(&tap_manager) as Arc<dyn TapManager>);

    let mut orphan = Command::new("sleep")
        .arg("60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = orphan.id().unwrap();
    let start_ticks = capture_start_time_ticks(pid).expect("Linux /proc/<pid>/stat");
    let vm_id = "gatehouse-fc-orphan0001";
    let artifact_dir = config.state_dir.join(vm_id);
    fs::create_dir_all(&artifact_dir).unwrap();
    fs::write(artifact_dir.join("rootfs.ext4"), b"orphan-rootfs").unwrap();
    let process_id = RuntimeProcessId::parse(format!("fc:{vm_id}")).unwrap();

    // Tampered identities are rejected with InvalidLaunch.
    assert!(matches!(
        backend
            .reconcile_runtime(
                &process_id,
                &PersistedRuntimeIdentity::Opaque {
                    process_id: process_id.as_str().to_owned(),
                },
            )
            .await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));
    let wrong_vm = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: "gatehouse-fc-other".to_owned(),
        pid,
        start_time_ticks: Some(start_ticks),
        api_socket: artifact_dir.join("api.sock").to_string_lossy().into_owned(),
        artifact_dir: artifact_dir.to_string_lossy().into_owned(),
        tap_name: None,
        firewall_handle: None,
    };
    assert!(matches!(
        backend.reconcile_runtime(&process_id, &wrong_vm).await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));
    let outside_sock = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: vm_id.to_owned(),
        pid,
        start_time_ticks: Some(start_ticks),
        api_socket: dir.path().join("other.sock").to_string_lossy().into_owned(),
        artifact_dir: artifact_dir.to_string_lossy().into_owned(),
        tap_name: None,
        firewall_handle: None,
    };
    assert!(matches!(
        backend.reconcile_runtime(&process_id, &outside_sock).await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));

    // Recycled PID: does NOT kill the unrelated process, cleans owned artifacts and releases TAP.
    let recycled = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: vm_id.to_owned(),
        pid,
        start_time_ticks: Some(start_ticks.wrapping_add(999)),
        api_socket: artifact_dir.join("api.sock").to_string_lossy().into_owned(),
        artifact_dir: artifact_dir.to_string_lossy().into_owned(),
        tap_name: Some("ghfc00001111".to_owned()),
        firewall_handle: None,
    };
    assert_eq!(
        backend
            .reconcile_runtime(&process_id, &recycled)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::SkippedUnverified
    );
    assert!(orphan.try_wait().unwrap().is_none());
    assert!(!artifact_dir.exists());
    assert_eq!(
        tap_manager.released.lock().unwrap().as_slice(),
        &["ghfc00001111"]
    );

    // Verified PID + start_time_ticks terminates the orphan, cleans artifacts, and releases TAP.
    fs::create_dir_all(&artifact_dir).unwrap();
    let verified = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: vm_id.to_owned(),
        pid,
        start_time_ticks: Some(start_ticks),
        api_socket: artifact_dir.join("api.sock").to_string_lossy().into_owned(),
        artifact_dir: artifact_dir.to_string_lossy().into_owned(),
        tap_name: Some("ghfc00002222".to_owned()),
        firewall_handle: None,
    };
    assert_eq!(
        backend
            .reconcile_runtime(&process_id, &verified)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::Terminated
    );
    let _ = orphan.wait().await;
    assert!(!artifact_dir.exists());
    assert_eq!(
        tap_manager.released.lock().unwrap().as_slice(),
        &["ghfc00001111", "ghfc00002222"]
    );
}

#[tokio::test]
async fn system_oci_unpacker_stages_outside_jailer_root_and_rejects_unsafe_tar() {
    use std::os::unix::fs::PermissionsExt;

    let jailed_dest = PathBuf::from("/state/j/firecracker/vm-1/root/resources/rootfs.ext4");
    assert_eq!(
        resolve_work_root(&jailed_dest, None).unwrap(),
        PathBuf::from("/state/j/firecracker/vm-1")
    );
    assert_eq!(
        resolve_work_root(&jailed_dest, Some(Path::new("/state/staging"))).unwrap(),
        PathBuf::from("/state/staging")
    );

    // Build a tar containing an escaping symlink (../../etc/passwd) to verify hardened extraction rejects it.
    let dir = short_tempdir();
    let bad_tar = dir.path().join("bad.tar");
    {
        let mut header = [0_u8; 512];
        header[..6].copy_from_slice(b"a/link");
        header[100..107].copy_from_slice(b"0000777");
        header[124..135].copy_from_slice(b"00000000000");
        header[136..147].copy_from_slice(b"00000000000");
        header[156] = b'2'; // symlink
        let target = b"../../outside";
        header[157..157 + target.len()].copy_from_slice(target);
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        header[148..156].fill(b' ');
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        let cksum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(cksum.as_bytes());
        let mut bytes = Vec::with_capacity(1536);
        bytes.extend_from_slice(&header);
        bytes.resize(1536, 0);
        fs::write(&bad_tar, bytes).unwrap();
    }

    let rm_log = dir.path().join("rm.log");
    let mock_puller = dir.path().join("mock-puller");
    fs::write(
        &mock_puller,
        format!(
            "#!/bin/sh\nset -eu\ncase \"$1\" in\n  create) exit 0 ;;\n  export) cp '{}' \"$3\" ;;\n  rm) echo \"$*\" >> '{}' ;;\n  *) exit 1 ;;\nesac\n",
            bad_tar.display(),
            rm_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&mock_puller, fs::Permissions::from_mode(0o755)).unwrap();

    let staging_root = dir.path().join("staging");
    let dest = dir.path().join("rootfs.ext4");
    let unpacker = SystemOciImageUnpacker::new(mock_puller.to_str().unwrap(), "mkfs.ext4")
        .with_staging_root(&staging_root);
    assert!(matches!(
        unpacker.unpack_to_ext4(PINNED_IMAGE, &dest, 64).await,
        Err(RuntimeError::InvalidLaunch { .. })
    ));
    assert!(!dest.exists());
    // Staging directory must have no leftover .oci-export or .oci-staging entries.
    assert_eq!(fs::read_dir(&staging_root).unwrap().count(), 0);
    assert!(fs::read_to_string(&rm_log).unwrap().contains("rm --force"));
}

#[derive(Default)]
struct MockNetworkEnforcer {
    verified: std::sync::atomic::AtomicBool,
    applied: StdMutex<Vec<(String, String)>>,
    removed: StdMutex<Vec<String>>,
}

#[async_trait]
impl NetworkEnforcer for MockNetworkEnforcer {
    async fn verify(&self) -> Result<EnforcerStatus, RuntimeError> {
        self.verified.store(true, Ordering::SeqCst);
        Ok(EnforcerStatus {
            is_verified: true,
            backend: "mock-nft".to_owned(),
            detail: "verified".to_owned(),
        })
    }

    fn is_verified(&self) -> bool {
        self.verified.load(Ordering::SeqCst)
    }

    async fn apply(
        &self,
        target: &EnforcementTarget,
        isolation: &NetworkIsolationSpec,
    ) -> Result<AppliedRuleHandle, RuntimeError> {
        let iface = match target {
            EnforcementTarget::TapInterface { tap_name } => tap_name.clone(),
            _ => return Err(RuntimeError::invalid("target", "expected TapInterface")),
        };
        let handle_id = format!("nft:gh_{}:{iface}", isolation.session_key);
        self.applied
            .lock()
            .unwrap()
            .push((iface, handle_id.clone()));
        Ok(AppliedRuleHandle { handle_id })
    }

    async fn remove(&self, handle_id: &str) -> Result<(), RuntimeError> {
        self.removed.lock().unwrap().push(handle_id.to_owned());
        Ok(())
    }
}

struct WorkspaceBuildCall {
    source_dir: PathBuf,
    destination: PathBuf,
    size_mib: u64,
    owner: (u32, u32),
}

#[derive(Default)]
struct MockWorkspaceDriveBuilder {
    calls: StdMutex<Vec<WorkspaceBuildCall>>,
}

#[async_trait]
impl WorkspaceDriveBuilder for MockWorkspaceDriveBuilder {
    async fn build_workspace_ext4(
        &self,
        source_dir: &Path,
        destination: &Path,
        size_mib: u64,
        owner: (u32, u32),
    ) -> Result<(), RuntimeError> {
        self.calls.lock().unwrap().push(WorkspaceBuildCall {
            source_dir: source_dir.to_path_buf(),
            destination: destination.to_path_buf(),
            size_mib,
            owner,
        });
        fs::write(destination, b"mock-workspace-ext4")
            .map_err(|error| RuntimeError::io("write mock workspace ext4", error))?;
        Ok(())
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn tap_isolation_pty_portforward_and_workspace_drive_work_end_to_end() {
    let dir = short_tempdir();
    let (mut config, _) = base_byo_config(&dir);
    config.is_network_isolation_enabled = true;
    let staged_dir = dir.path().join("staged-repo");
    fs::create_dir_all(&staged_dir).unwrap();
    fs::write(staged_dir.join("README.md"), b"hello").unwrap();

    let server_state = Arc::new(MockServerState::default());
    let tap_manager = Arc::new(MockTapManager::default());
    let enforcer = Arc::new(MockNetworkEnforcer::default());
    let ws_builder = Arc::new(MockWorkspaceDriveBuilder::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_tap_manager(Arc::clone(&tap_manager) as Arc<dyn TapManager>)
        .with_network_enforcer(Arc::clone(&enforcer) as Arc<dyn NetworkEnforcer>)
        .with_workspace_builder(Arc::clone(&ws_builder) as Arc<dyn WorkspaceDriveBuilder>)
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));

    // Before verify(), NetworkIsolation is NOT advertised and Policy fails closed.
    assert!(
        !backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );
    assert!(backend.capabilities().contains(&RuntimeCapability::Pty));

    backend.verify_network_isolation().await.unwrap();
    assert!(
        backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    let mut spec = non_root_spec("/usr/bin/opencode", NetworkPolicy::Policy);
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "sessfc1".to_owned(),
        proxy_address: "10.0.0.2:8080".parse().unwrap(),
        dns_servers: vec![],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![],
    });
    spec.proxy_ca_pem =
        Some("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n".into());
    spec.published_ports.push(PublishedPort {
        name: "opencode-http".to_owned(),
        container_port: 4096,
    });
    spec.staged_workspace = Some(StagedWorkspaceInput::Directory {
        host_path: staged_dir.clone(),
    });

    let process = backend.spawn(spec).await.unwrap();
    assert_eq!(enforcer.applied.lock().unwrap().len(), 1);
    {
        let ws_calls = ws_builder.calls.lock().unwrap();
        assert_eq!(ws_calls.len(), 1);
        assert_eq!(ws_calls[0].source_dir, staged_dir);
        assert!(ws_calls[0].destination.ends_with("workspace.ext4"));
        assert_eq!(ws_calls[0].size_mib, 128);
        assert_eq!(ws_calls[0].owner, (1000, 1000));
    }

    // Wait for mock supervisor to process Exec and emit initial stdout before inspecting recorded Exec.
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"guest-ready\n"
    );
    // Verify /drives/workspace was attached and Exec carries proxy_ca_pem + has_workspace_drive.
    let api_paths: Vec<String> = server_state
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert!(api_paths.contains(&"/drives/workspace".to_owned()));
    match &server_state.exec_requests.lock().unwrap()[0] {
        SupervisorRequest::Exec {
            proxy_ca_pem,
            has_workspace_drive,
            ..
        } => {
            assert!(proxy_ca_pem.is_some());
            assert!(*has_workspace_drive);
        }
        other => panic!("expected Exec, got {other:?}"),
    }

    // Verify persisted identity carries firewall_handle.
    let fw_handle = match process.persisted_identity() {
        PersistedRuntimeIdentity::FirecrackerVm {
            firewall_handle, ..
        } => firewall_handle.expect("expected firewall_handle"),
        other => panic!("unexpected identity: {other:?}"),
    };

    // Exercise base64 vsock PTY mux concurrent with harness stdio.
    let pty = backend
        .spawn_pty(PtySpec {
            process_id: process.id().clone(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Unix {
                uid: 1000,
                gid: 1000,
                supplementary_groups: vec![],
            },
            columns: 100,
            rows: 30,
            command: None,
        })
        .await
        .unwrap();
    pty.write(b"hello-fc-pty\n").await.unwrap();
    assert_eq!(
        pty.read().await.unwrap().unwrap().as_ref(),
        b"hello-fc-pty\n"
    );
    pty.resize(120, 40).await.unwrap();
    pty.signal(ProcessSignal::Interrupt).await.unwrap();
    pty.close().await.unwrap();

    // Exercise dedicated vsock port 5201 loopback HTTP forwarder.
    assert_eq!(process.endpoints().len(), 1);
    assert!(process.endpoints()[0].address.ip().is_loopback());
    let mut tcp = tokio::net::TcpStream::connect(process.endpoints()[0].address)
        .await
        .unwrap();
    tcp.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    tcp.read_to_end(&mut resp).await.unwrap();
    assert!(String::from_utf8_lossy(&resp).contains("200 OK"));

    // Verify destroy removes firewall handle and releases TAP.
    backend.destroy(process.id()).await.unwrap();
    assert_eq!(enforcer.removed.lock().unwrap().as_slice(), &[fw_handle]);
    assert_eq!(
        tap_manager.allocated.lock().unwrap().as_slice(),
        tap_manager.released.lock().unwrap().as_slice()
    );

    // Verify reconcile removes firewall handle even on recycled-PID SkippedUnverified path.
    let mut orphan = Command::new("sleep")
        .arg("60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = orphan.id().unwrap();
    let start_ticks = capture_start_time_ticks(pid).unwrap();
    let vm_id = "gatehouse-fc-recycledfw01";
    let artifact_dir = config.state_dir.join(vm_id);
    fs::create_dir_all(&artifact_dir).unwrap();
    let process_id = RuntimeProcessId::parse(format!("fc:{vm_id}")).unwrap();
    let recycled = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: vm_id.to_owned(),
        pid,
        start_time_ticks: Some(start_ticks.wrapping_add(555)),
        api_socket: artifact_dir.join("api.sock").to_string_lossy().into_owned(),
        artifact_dir: artifact_dir.to_string_lossy().into_owned(),
        tap_name: Some("ghfc99998888".to_owned()),
        firewall_handle: Some("nft:gh_recycled:ghfc99998888".to_owned()),
    };
    assert_eq!(
        backend
            .reconcile_runtime(&process_id, &recycled)
            .await
            .unwrap(),
        RuntimeReconcileOutcome::SkippedUnverified
    );
    let _ = orphan.start_kill();
    let _ = orphan.wait().await;
    assert!(
        enforcer
            .removed
            .lock()
            .unwrap()
            .contains(&"nft:gh_recycled:ghfc99998888".to_owned())
    );
    assert!(BASE64.decode(b"aGk=").is_ok());
}

#[tokio::test]
async fn firecracker_destroy_propagates_enforcer_error_and_pty_drop_unregisters() {
    use orch_network::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus, NetworkEnforcer};
    use orch_runtime::{NetworkIsolationSpec, PtySpec};

    struct FailingRemoveEnforcer;
    #[async_trait]
    impl NetworkEnforcer for FailingRemoveEnforcer {
        async fn verify(&self) -> Result<EnforcerStatus, RuntimeError> {
            Ok(EnforcerStatus {
                is_verified: true,
                backend: "mock".into(),
                detail: "ok".into(),
            })
        }
        fn is_verified(&self) -> bool {
            true
        }
        async fn apply(
            &self,
            _target: &EnforcementTarget,
            _isolation: &NetworkIsolationSpec,
        ) -> Result<AppliedRuleHandle, RuntimeError> {
            Ok(AppliedRuleHandle {
                handle_id: "nft:gh_fail:ghfc01".into(),
            })
        }
        async fn remove(&self, _handle_id: &str) -> Result<(), RuntimeError> {
            Err(RuntimeError::Backend("mock firewall remove failure".into()))
        }
    }

    let dir = short_tempdir();
    let (mut config, _) = base_byo_config(&dir);
    config.is_network_isolation_enabled = true;
    let server_state = Arc::new(MockServerState::default());
    let tap_manager = Arc::new(MockTapManager::default());
    let backend = FirecrackerBackend::new(config.clone())
        .unwrap()
        .with_tap_manager(Arc::clone(&tap_manager) as Arc<dyn TapManager>)
        .with_network_enforcer(Arc::new(FailingRemoveEnforcer))
        .with_vmm_launcher(Arc::new(MockVmmLauncher {
            state: Arc::clone(&server_state),
            vsock_port: config.vsock.supervisor_port,
        }));
    backend.verify_network_isolation().await.unwrap();

    let mut spec = non_root_spec("/usr/bin/codex", NetworkPolicy::Policy);
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "sessfc2".to_owned(),
        proxy_address: "10.0.0.2:8080".parse().unwrap(),
        dns_servers: vec![],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![],
    });
    let process = backend.spawn(spec).await.unwrap();

    // Open and drop a PTY without calling close() to exercise Drop unregistration.
    let pty = backend
        .spawn_pty(PtySpec {
            process_id: process.id().clone(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Unix {
                uid: 1000,
                gid: 1000,
                supplementary_groups: vec![],
            },
            columns: 80,
            rows: 24,
            command: None,
        })
        .await
        .unwrap();
    drop(pty);

    let err = backend
        .destroy(process.id())
        .await
        .expect_err("enforcer.remove error must propagate from destroy()");
    assert!(err.to_string().contains("mock firewall remove failure"));
}
