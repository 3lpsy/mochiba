use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::Compression;
use flate2::write::GzEncoder;
use gatehouse_wire::{HarnessKind, RuntimeCapability};
use orch_runtime::{
    BackendKind, ExecutionBackend, HarnessAuthFile, LaunchSpec, Mount, NetworkPolicy,
    PersistedRuntimeIdentity, ProcessInspection, ProcessSignal, PublishedPort, RuntimeError,
    RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome, SecretString,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tar::{Builder, EntryType, Header};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{Mutex, Notify, mpsc};
use uuid::Uuid;

use crate::image::{ExtractionBudget, extract_layer_archive, unpack_oci_layout};
use crate::supervisor::{SupervisorReader, SupervisorStream, SupervisorWriter};
use crate::xml::{DomainXmlSpec, build_domain_xml, escape_xml};
use crate::{
    CommandOutput, CommandRunner, DomainDefaults, ImageSourceMode, LibvirtBackend,
    LibvirtBackendConfig, SupervisorConnector, SupervisorEndpoint, SupervisorEvent,
    SupervisorExecSpec, SupervisorMount, SupervisorRequest, SupervisorTransport, ToolPaths,
    UnixSupervisorConnector,
};

fn pinned_image_with_digest(hex_digest: &str) -> String {
    format!("registry.example.invalid/agent@sha256:{hex_digest}")
}

fn pinned_image(hex_char: char) -> String {
    pinned_image_with_digest(&hex_char.to_string().repeat(64))
}

fn ok_out(stdout: &str) -> CommandOutput {
    CommandOutput {
        exit_code: Some(0),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

fn err_out(stderr: &str) -> CommandOutput {
    CommandOutput {
        exit_code: Some(1),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

#[derive(Debug, Clone)]
struct RecordedCall {
    program: String,
    args: Vec<String>,
}

#[derive(Debug, Clone)]
struct MockDomain {
    uuid: Uuid,
    state: String,
    persistent: bool,
}

#[derive(Default)]
struct MockHypervisorState {
    calls: Vec<RecordedCall>,
    domains: BTreeMap<String, MockDomain>,
    last_xml: Option<String>,
    oci_tar_payload: Option<Vec<u8>>,
    raw_blob_payload: Option<Vec<u8>>,
    saw_guest_metadata: bool,
    saw_exec_bit: bool,
    simulate_destroy_not_running: bool,
}

struct MockRunner {
    state: Arc<Mutex<MockHypervisorState>>,
}

impl MockRunner {
    fn new(state: Arc<Mutex<MockHypervisorState>>) -> Self {
        Self { state }
    }
}

#[async_trait]
impl CommandRunner for MockRunner {
    async fn run(
        &self,
        program: &str,
        args: &[OsString],
        cwd: Option<&Path>,
        _timeout: Duration,
    ) -> Result<CommandOutput, RuntimeError> {
        let str_args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let mut state = self.state.lock().await;
        state.calls.push(RecordedCall {
            program: program.to_owned(),
            args: str_args.clone(),
        });

        match program {
            "oras" => Ok(handle_mock_oras(&state, &str_args)),
            "mkfs.ext4" => {
                let rootfs = PathBuf::from(&str_args[1]);
                let ext4 = PathBuf::from(&str_args[3]);
                if rootfs.join("etc/gatehouse-vm.json").is_file() {
                    state.saw_guest_metadata = true;
                }
                if let Ok(meta) = fs::metadata(rootfs.join("usr/local/bin/agent")) {
                    state.saw_exec_bit = meta.permissions().mode() & 0o111 != 0;
                }
                fs::write(ext4, b"ext4-rootfs").unwrap();
                Ok(ok_out("mkfs ok"))
            }
            "qemu-img" => {
                let dest = if str_args.first().map(String::as_str) == Some("convert") {
                    PathBuf::from(&str_args[6])
                } else {
                    PathBuf::from(&str_args[7])
                };
                fs::write(dest, b"qcow2-disk").unwrap();
                Ok(ok_out("qemu-img ok"))
            }
            "cloud-localds" => {
                let dir = cwd.expect("cloud-localds cwd");
                assert!(dir.join("user-data").is_file());
                assert!(dir.join("meta-data").is_file());
                fs::write(dir.join("seed.iso"), b"seed-iso").unwrap();
                Ok(ok_out("seed ok"))
            }
            "virsh" => Ok(handle_mock_virsh(&mut state, &str_args)),
            _ => Ok(err_out("unexpected tool")),
        }
    }
}

fn handle_mock_oras(state: &MockHypervisorState, str_args: &[String]) -> CommandOutput {
    if str_args.first().map(String::as_str) == Some("copy") {
        let layout_idx = str_args
            .iter()
            .position(|arg| arg == "--to-oci-layout")
            .unwrap();
        let out_dir = PathBuf::from(&str_args[layout_idx + 1]);
        let tar_bytes = state
            .oci_tar_payload
            .clone()
            .unwrap_or_else(build_sample_oci_layer_gz);
        write_oci_layout(&out_dir, &tar_bytes);
        return ok_out("copied");
    }
    if str_args.first().map(String::as_str) == Some("blob") {
        let out_idx = str_args.iter().position(|arg| arg == "--output").unwrap();
        let raw_out = PathBuf::from(&str_args[out_idx + 1]);
        let payload = state
            .raw_blob_payload
            .clone()
            .unwrap_or_else(|| b"raw-disk-image".to_vec());
        fs::write(raw_out, payload).unwrap();
        return ok_out("fetched");
    }
    err_out("unexpected oras invocation")
}

fn find_domain_key(domains: &BTreeMap<String, MockDomain>, target: &str) -> Option<String> {
    if domains.contains_key(target) {
        return Some(target.to_owned());
    }
    domains
        .iter()
        .find(|(_, dom)| dom.uuid.to_string() == target)
        .map(|(name, _)| name.clone())
}

fn handle_mock_virsh(state: &mut MockHypervisorState, str_args: &[String]) -> CommandOutput {
    let sub = str_args.get(2).map_or("", String::as_str);
    let target = str_args.get(3).map_or("", String::as_str);
    match sub {
        "create" => {
            let xml = fs::read_to_string(target).unwrap();
            let name = extract_tag(&xml, "name").unwrap();
            let uuid = Uuid::parse_str(&extract_tag(&xml, "uuid").unwrap()).unwrap();
            state.last_xml = Some(xml);
            state.domains.insert(
                name,
                MockDomain {
                    uuid,
                    state: "running".to_owned(),
                    persistent: false,
                },
            );
            ok_out("Domain created")
        }
        "domuuid" => match find_domain_key(&state.domains, target) {
            Some(key) => ok_out(&format!("{}\n", state.domains[&key].uuid)),
            None => err_out("error: failed to get domain"),
        },
        "domstate" => match find_domain_key(&state.domains, target) {
            Some(key) => ok_out(&format!("{}\n", state.domains[&key].state)),
            None => err_out("error: domain not found"),
        },
        "destroy" => match find_domain_key(&state.domains, target) {
            Some(key) => {
                if state.simulate_destroy_not_running {
                    state.domains.get_mut(&key).unwrap().state = "shut off".to_owned();
                    return err_out(
                        "error: Requested operation is not valid: domain is not running",
                    );
                }
                if state.domains[&key].persistent {
                    state.domains.get_mut(&key).unwrap().state = "shut off".to_owned();
                } else {
                    state.domains.remove(&key);
                }
                ok_out("Domain destroyed")
            }
            None => err_out("error: domain not found"),
        },
        "shutdown" => match find_domain_key(&state.domains, target) {
            Some(key) => {
                state.domains.get_mut(&key).unwrap().state = "shut off".to_owned();
                ok_out("Domain shutting down")
            }
            None => err_out("error: domain not found"),
        },
        "undefine" => match find_domain_key(&state.domains, target) {
            Some(key) => {
                state.domains.remove(&key);
                ok_out("Domain undefined")
            }
            None => err_out("error: domain not found"),
        },
        "nwfilter-list" => ok_out("UUID Name\n"),
        "nwfilter-define" => ok_out("Network filter defined"),
        "nwfilter-undefine" => ok_out("Network filter undefined"),
        _ => err_out("unexpected virsh subcommand"),
    }
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].to_owned())
}

#[derive(Default)]
struct MockSupervisorState {
    requests: Vec<SupervisorRequest>,
    override_ready_uuid: Option<Uuid>,
    support_vsock: bool,
    stall_stdin_writes: bool,
    delay_ready: Option<Duration>,
    connected_notify: Option<Arc<Notify>>,
}

struct MockSupervisorConnector {
    state: Arc<Mutex<MockSupervisorState>>,
}

struct MockWriter {
    state: Arc<Mutex<MockSupervisorState>>,
    events_tx: mpsc::Sender<SupervisorEvent>,
}

struct MockReader {
    events_rx: mpsc::Receiver<SupervisorEvent>,
}

#[async_trait]
impl SupervisorWriter for MockWriter {
    #[allow(clippy::too_many_lines)]
    async fn send_request(&mut self, request: &SupervisorRequest) -> Result<(), RuntimeError> {
        let stall = {
            let mut guard = self.state.lock().await;
            guard.requests.push(request.clone());
            guard.stall_stdin_writes
        };
        match request {
            SupervisorRequest::Exec(_) => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::Stdout {
                        data_base64: BASE64.encode(b"guest-stdout\n"),
                    })
                    .await;
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::Stderr {
                        data_base64: BASE64.encode(b"guest-stderr\n"),
                    })
                    .await;
            }
            SupervisorRequest::Stdin { data_base64 } => {
                if stall {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::Stdout {
                        data_base64: data_base64.clone(),
                    })
                    .await;
            }
            SupervisorRequest::CloseStdin => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::Exited {
                        code: Some(0),
                        signal: None,
                    })
                    .await;
            }
            SupervisorRequest::Signal { .. } => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::Exited {
                        code: None,
                        signal: Some(15),
                    })
                    .await;
            }
            SupervisorRequest::PtyOpen { pty_id, .. } => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::PtyOpened {
                        pty_id: pty_id.clone(),
                    })
                    .await;
            }
            SupervisorRequest::PtyInput {
                pty_id,
                data_base64,
            } => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::PtyOutput {
                        pty_id: pty_id.clone(),
                        data_base64: data_base64.clone(),
                    })
                    .await;
            }
            SupervisorRequest::PtyResize { .. }
            | SupervisorRequest::PtySignal { .. }
            | SupervisorRequest::PortClose { .. } => {}
            SupervisorRequest::PtyClose { pty_id } => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::PtyClosed {
                        pty_id: pty_id.clone(),
                    })
                    .await;
            }
            SupervisorRequest::PortOpen { stream_id, .. } => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::PortOpened {
                        stream_id: stream_id.clone(),
                    })
                    .await;
            }
            SupervisorRequest::PortData { stream_id, .. } => {
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::PortData {
                        stream_id: stream_id.clone(),
                        data_base64: BASE64
                            .encode(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
                    })
                    .await;
                let _ = self
                    .events_tx
                    .send(SupervisorEvent::PortClose {
                        stream_id: stream_id.clone(),
                    })
                    .await;
            }
        }
        Ok(())
    }
}

#[async_trait]
impl SupervisorReader for MockReader {
    async fn recv_event(&mut self) -> Result<Option<SupervisorEvent>, RuntimeError> {
        Ok(self.events_rx.recv().await)
    }
}

#[async_trait]
impl SupervisorConnector for MockSupervisorConnector {
    fn is_vsock_supported(&self) -> bool {
        self.state.try_lock().is_ok_and(|guard| guard.support_vsock)
    }

    async fn connect(
        &self,
        endpoint: &SupervisorEndpoint,
        domain_uuid: Uuid,
    ) -> Result<SupervisorStream, RuntimeError> {
        if let SupervisorEndpoint::VirtioSerial { socket_path } = endpoint {
            let _ = fs::write(socket_path, b"mock-sock");
        }
        let (events_tx, events_rx) = mpsc::channel(16);
        let (ready_uuid, delay, notify) = {
            let guard = self.state.lock().await;
            (
                guard.override_ready_uuid.unwrap_or(domain_uuid),
                guard.delay_ready,
                guard.connected_notify.clone(),
            )
        };
        if let Some(notify) = notify {
            notify.notify_waiters();
        }
        let tx = events_tx.clone();
        tokio::spawn(async move {
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            let _ = tx
                .send(SupervisorEvent::Ready {
                    domain_uuid: ready_uuid.to_string(),
                    capabilities: vec![],
                })
                .await;
        });
        Ok(SupervisorStream {
            writer: Box::new(MockWriter {
                state: Arc::clone(&self.state),
                events_tx,
            }),
            reader: Box::new(MockReader { events_rx }),
        })
    }
}

fn build_sample_oci_layer_gz() -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut tar = Builder::new(&mut encoder);
        let payload = b"#!/bin/sh\necho hi\n";
        let mut header = Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o6755);
        header.set_cksum();
        tar.append_data(&mut header, "usr/local/bin/agent", &payload[..])
            .unwrap();
        tar.finish().unwrap();
    }
    encoder.finish().unwrap()
}

/// Write an OCI layout and return the root manifest's sha256 hex digest.
fn write_oci_layout(dir: &Path, layer_gz: &[u8]) -> String {
    let blobs = dir.join("blobs/sha256");
    fs::create_dir_all(&blobs).unwrap();
    let layer_hex = hex::encode(Sha256::digest(layer_gz));
    fs::write(blobs.join(&layer_hex), layer_gz).unwrap();

    let manifest = json!({
        "schemaVersion": 2,
        "layers": [{
            "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
            "digest": format!("sha256:{layer_hex}"),
            "size": layer_gz.len(),
        }]
    })
    .to_string();
    let manifest_hex = hex::encode(Sha256::digest(manifest.as_bytes()));
    fs::write(blobs.join(&manifest_hex), manifest.as_bytes()).unwrap();

    let index = json!({
        "schemaVersion": 2,
        "manifests": [{
            "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "digest": format!("sha256:{manifest_hex}"),
            "size": manifest.len(),
        }]
    })
    .to_string();
    fs::write(dir.join("index.json"), index).unwrap();
    manifest_hex
}

fn sample_oci_manifest_digest() -> String {
    let tmp = tempfile::tempdir().unwrap();
    write_oci_layout(tmp.path(), &build_sample_oci_layer_gz())
}

fn sample_oci_config(root: &Path) -> LibvirtBackendConfig {
    LibvirtBackendConfig {
        connection_uri: "qemu:///system".to_owned(),
        state_directory: root.join("state"),
        network: "gatehouse-net".to_owned(),
        nwfilter: Some("gatehouse-egress".to_owned()),
        is_network_isolation_enabled: false,
        is_guest_pty_enabled: true,
        is_port_forward_enabled: true,
        image_source: ImageSourceMode::OciContainer {
            kernel_path: PathBuf::from("/boot/vmlinuz-guest"),
            initrd_path: Some(PathBuf::from("/boot/initrd-guest")),
            kernel_cmdline: "console=ttyS0 root=/dev/vda rw".to_owned(),
            default_image: Some(pinned_image_with_digest(&sample_oci_manifest_digest())),
        },
        supervisor_transport: SupervisorTransport::VirtioSerial {
            socket_directory: root.join("sockets"),
        },
        defaults: DomainDefaults::default(),
        tools: ToolPaths::default(),
    }
}

fn sample_spec() -> LaunchSpec {
    let mut spec = LaunchSpec::new("agent", "/workspace", "/home/agent");
    spec.identity = RuntimeIdentity::Unix {
        uid: 10_001,
        gid: 10_001,
        supplementary_groups: Vec::new(),
    };
    spec.container_image = Some(pinned_image_with_digest(&sample_oci_manifest_digest()));
    spec.environment
        .insert_secret("API_KEY", "top-secret")
        .unwrap();
    spec
}

#[test]
fn config_validation_rejects_remote_uris_query_injection_and_vsock_on_default_connector() {
    let tmp = tempfile::tempdir().unwrap();
    let base = sample_oci_config(tmp.path());
    base.ensure_valid().unwrap();

    for bad_uri in [
        "tcp://127.0.0.1",
        "qemu+ssh://host/system?command=/bin/sh",
        "qemu+ssh://-oProxyCommand=id/system",
        "qemu+tls://",
    ] {
        let mut cfg = base.clone();
        cfg.connection_uri = bad_uri.to_owned();
        assert!(cfg.ensure_valid().is_err(), "{bad_uri}");
    }

    let mut bad_net = base.clone();
    bad_net.network = "bad net!".to_owned();
    assert!(bad_net.ensure_valid().is_err());

    let mut bad_filter = base.clone();
    bad_filter.nwfilter = Some("bad/filter".to_owned());
    assert!(bad_filter.ensure_valid().is_err());

    let mut bad_vcpus = base.clone();
    bad_vcpus.defaults.vcpus = 0;
    assert!(bad_vcpus.ensure_valid().is_err());

    let mut bad_root = base.clone();
    bad_root.defaults.uid = 0;
    assert!(bad_root.ensure_valid().is_err());

    let mut vsock_cfg = base.clone();
    vsock_cfg.supervisor_transport = SupervisorTransport::Vsock;
    assert!(matches!(
        LibvirtBackend::new(vsock_cfg),
        Err(RuntimeError::Unsupported(_))
    ));

    let mut bad_disk_mode = base;
    bad_disk_mode.image_source = ImageSourceMode::VmDisk {
        base_disk_image: None,
        default_disk_blob: None,
    };
    assert!(bad_disk_mode.ensure_valid().is_err());
}

#[test]
fn domain_xml_escapes_special_chars_and_enforces_network_and_canonical_mount_rules() {
    assert_eq!(
        escape_xml(r#"a&b<c>d"e'f"#, "test").unwrap(),
        "a&amp;b&lt;c&gt;d&quot;e&apos;f"
    );
    assert!(escape_xml("bad\nline", "test").is_err());

    let tmp = tempfile::tempdir().unwrap();
    let work_dir = tmp.path().join("work");
    fs::create_dir_all(&work_dir).unwrap();
    let uuid = Uuid::now_v7();
    let oci_source = ImageSourceMode::OciContainer {
        kernel_path: PathBuf::from("/boot/vmlinuz & 1"),
        initrd_path: Some(PathBuf::from("/boot/initrd")),
        kernel_cmdline: "console=ttyS0 root=/dev/vda".to_owned(),
        default_image: None,
    };
    let supervisor = SupervisorEndpoint::VirtioSerial {
        socket_path: PathBuf::from("/run/gatehouse/dom.sock"),
    };
    let xml = build_domain_xml(&DomainXmlSpec {
        domain_name: "gatehouse-test",
        domain_uuid: uuid,
        vcpus: 4,
        memory_kib: 1_048_576,
        disk_path: Path::new("/var/lib/gatehouse/session.qcow2"),
        seed_iso_path: None,
        image_source: &oci_source,
        network_policy: NetworkPolicy::Outbound,
        network_name: "gatehouse-net",
        nwfilter: Some("gatehouse-egress"),
        mounts: &[Mount {
            source: work_dir.clone(),
            target: PathBuf::from("/workspace"),
            is_read_only: true,
        }],
        supervisor: &supervisor,
    })
    .unwrap();
    assert!(xml.contains("<kernel>/boot/vmlinuz &amp; 1</kernel>"));
    assert!(xml.contains(r#"<filterref filter="gatehouse-egress"/>"#));
    assert!(xml.contains("org.gatehouse.supervisor.0"));
    assert!(xml.contains("<readonly/>"));

    let no_net_xml = build_domain_xml(&DomainXmlSpec {
        domain_name: "gatehouse-test",
        domain_uuid: uuid,
        vcpus: 2,
        memory_kib: 524_288,
        disk_path: Path::new("/var/lib/gatehouse/session.qcow2"),
        seed_iso_path: Some(Path::new("/var/lib/gatehouse/seed.iso")),
        image_source: &ImageSourceMode::VmDisk {
            base_disk_image: Some(PathBuf::from("/var/lib/libvirt/base.qcow2")),
            default_disk_blob: None,
        },
        network_policy: NetworkPolicy::None,
        network_name: "gatehouse-net",
        nwfilter: None,
        mounts: &[],
        supervisor: &SupervisorEndpoint::Vsock {
            cid: 42,
            port: 5252,
        },
    })
    .unwrap();
    assert!(!no_net_xml.contains("<interface"));
    assert!(no_net_xml.contains(r#"<boot dev="hd"/>"#));
    assert!(no_net_xml.contains(r#"<vsock model="virtio"><cid auto="no" address="42"/></vsock>"#));
    assert!(no_net_xml.contains("seed.iso"));

    // Forbidden host runtime dirs and symlinks pointing to them are rejected.
    let link_to_run = tmp.path().join("sneaky-run");
    std::os::unix::fs::symlink("/run", &link_to_run).unwrap();
    for bad_source in [
        PathBuf::from("/run"),
        PathBuf::from("/run/libvirt/libvirt-sock"),
        link_to_run,
    ] {
        let res = build_domain_xml(&DomainXmlSpec {
            domain_name: "gatehouse-test",
            domain_uuid: uuid,
            vcpus: 2,
            memory_kib: 524_288,
            disk_path: Path::new("/var/lib/gatehouse/session.qcow2"),
            seed_iso_path: None,
            image_source: &oci_source,
            network_policy: NetworkPolicy::None,
            network_name: "gatehouse-net",
            nwfilter: None,
            mounts: &[Mount {
                source: bad_source,
                target: PathBuf::from("/workspace"),
                is_read_only: false,
            }],
            supervisor: &supervisor,
        });
        assert!(res.is_err());
    }
}

#[test]
fn oci_extraction_preserves_sanitized_modes_and_blocks_host_symlink_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside-host");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"host-secret").unwrap();

    // 1. Mode preservation (0o6755 -> 0o755, execute preserved and setuid/setgid stripped).
    let bundle = tmp.path().join("oci-bundle");
    let manifest_hex = write_oci_layout(&bundle, &build_sample_oci_layer_gz());
    let layout_rootfs = tmp.path().join("layout-rootfs");
    fs::create_dir_all(&layout_rootfs).unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024);
    unpack_oci_layout(&bundle, &manifest_hex, &layout_rootfs, &mut budget).unwrap();
    let agent_mode = fs::metadata(layout_rootfs.join("usr/local/bin/agent"))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(agent_mode, 0o755);

    // Pinned digest mismatch fails closed.
    assert!(unpack_oci_layout(&bundle, &"0".repeat(64), &layout_rootfs, &mut budget).is_err());

    // 2. Absolute symlink followed by write, whiteout, opaque whiteout, or hardlink MUST fail.
    let escape_cases = [
        ("write-through-symlink", "pwn/hijack.txt"),
        ("whiteout-through-symlink", "pwn/.wh.keep.txt"),
        ("opaque-through-symlink", "pwn/.wh..wh..opq"),
    ];
    for (case_name, second_entry) in escape_cases {
        let rootfs = tmp.path().join(case_name);
        fs::create_dir_all(&rootfs).unwrap();
        let tar_path = tmp.path().join(format!("{case_name}.tar"));
        {
            let mut tar = Builder::new(File::create(&tar_path).unwrap());
            let mut sym = Header::new_gnu();
            sym.set_entry_type(EntryType::Symlink);
            sym.set_size(0);
            tar.append_link(&mut sym, "pwn", &outside).unwrap();
            let mut h = Header::new_gnu();
            h.set_size(4);
            h.set_cksum();
            tar.append_data(&mut h, second_entry, &b"evil"[..]).unwrap();
            tar.finish().unwrap();
        }
        assert!(
            extract_layer_archive(&tar_path, None, false, &rootfs, &mut budget).is_err(),
            "{case_name}"
        );
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "host-secret"
        );
        assert!(!outside.join("hijack.txt").exists());
    }

    // 3. Hardlink through a symlink ancestor or targeting a symlink fails closed.
    let hardlink_rootfs = tmp.path().join("hardlink-escape");
    fs::create_dir_all(&hardlink_rootfs).unwrap();
    let hardlink_tar = tmp.path().join("hardlink-escape.tar");
    {
        let mut tar = Builder::new(File::create(&hardlink_tar).unwrap());
        let mut sym = Header::new_gnu();
        sym.set_entry_type(EntryType::Symlink);
        sym.set_size(0);
        tar.append_link(&mut sym, "pwn", &outside).unwrap();
        let mut link = Header::new_gnu();
        link.set_entry_type(EntryType::Link);
        link.set_size(0);
        tar.append_link(&mut link, "stolen.txt", "pwn/keep.txt")
            .unwrap();
        tar.finish().unwrap();
    }
    assert!(
        extract_layer_archive(&hardlink_tar, None, false, &hardlink_rootfs, &mut budget).is_err()
    );

    // 4. Special FIFO fails closed.
    let fifo_tar = tmp.path().join("fifo.tar");
    {
        let mut tar = Builder::new(File::create(&fifo_tar).unwrap());
        let mut h = Header::new_gnu();
        h.set_entry_type(EntryType::Fifo);
        h.set_size(0);
        h.set_cksum();
        tar.append_data(&mut h, "dev/pipe", &[][..]).unwrap();
        tar.finish().unwrap();
    }
    assert!(extract_layer_archive(&fifo_tar, None, false, &layout_rootfs, &mut budget).is_err());
}

#[test]
fn multi_arch_oci_index_resolves_host_platform_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("multiarch");
    let blobs = bundle.join("blobs/sha256");
    fs::create_dir_all(&blobs).unwrap();

    let layer_gz = build_sample_oci_layer_gz();
    let layer_hex = hex::encode(Sha256::digest(&layer_gz));
    fs::write(blobs.join(&layer_hex), &layer_gz).unwrap();

    let manifest = json!({
        "schemaVersion": 2,
        "layers": [{
            "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
            "digest": format!("sha256:{layer_hex}"),
            "size": layer_gz.len(),
        }]
    })
    .to_string();
    let manifest_hex = hex::encode(Sha256::digest(manifest.as_bytes()));
    fs::write(blobs.join(&manifest_hex), manifest.as_bytes()).unwrap();

    let host_arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let multi_index = json!({
        "schemaVersion": 2,
        "manifests": [
            {
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "digest": format!("sha256:{}", "f".repeat(64)),
                "size": 10,
                "platform": { "os": "linux", "architecture": "mips64le" }
            },
            {
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "digest": format!("sha256:{manifest_hex}"),
                "size": manifest.len(),
                "platform": { "os": "linux", "architecture": host_arch }
            }
        ]
    })
    .to_string();
    let multi_hex = hex::encode(Sha256::digest(multi_index.as_bytes()));
    fs::write(blobs.join(&multi_hex), multi_index.as_bytes()).unwrap();

    let root_index = json!({
        "schemaVersion": 2,
        "manifests": [{
            "mediaType": "application/vnd.oci.image.index.v1+json",
            "digest": format!("sha256:{multi_hex}"),
            "size": multi_index.len(),
        }]
    })
    .to_string();
    fs::write(bundle.join("index.json"), root_index).unwrap();

    let rootfs = tmp.path().join("rootfs");
    fs::create_dir_all(&rootfs).unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024);
    unpack_oci_layout(&bundle, &multi_hex, &rootfs, &mut budget).unwrap();
    assert!(rootfs.join("usr/local/bin/agent").is_file());
}

#[tokio::test]
async fn oci_container_spawn_stream_inspect_and_destroy_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let work_dir = tmp.path().join("workspace");
    fs::create_dir_all(&work_dir).unwrap();
    let config = sample_oci_config(tmp.path());
    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState::default()));
    let backend = LibvirtBackend::with_deps(
        config.clone(),
        Arc::new(MockRunner::new(Arc::clone(&hv_state))),
        Arc::new(MockSupervisorConnector {
            state: Arc::clone(&sup_state),
        }),
    )
    .unwrap();

    assert_eq!(backend.kind(), BackendKind::Libvirt);
    let mut spec = sample_spec();
    spec.mounts.push(Mount {
        source: work_dir,
        target: PathBuf::from("/workspace"),
        is_read_only: false,
    });
    let process = backend.spawn(spec).await.unwrap();
    let PersistedRuntimeIdentity::LibvirtDomain {
        domain_name,
        domain_uuid,
        artifact_dir,
        ..
    } = process.persisted_identity()
    else {
        panic!("expected LibvirtDomain identity");
    };
    assert!(domain_name.starts_with("gatehouse-"));
    assert!(Uuid::parse_str(&domain_uuid).is_ok());
    assert!(Path::new(&artifact_dir).is_dir());
    assert!(hv_state.lock().await.saw_guest_metadata);
    assert!(hv_state.lock().await.saw_exec_bit);
    assert!(hv_state.lock().await.calls.iter().any(|call| {
        call.program == "oras"
            && call.args.first().map(String::as_str) == Some("copy")
            && call.args.iter().any(|arg| arg == "--to-oci-layout")
    }));

    let last_xml = hv_state.lock().await.last_xml.clone().unwrap();
    assert!(!last_xml.contains("top-secret"));
    assert!(sup_state.lock().await.requests.iter().any(|req| {
        matches!(
            req,
            SupervisorRequest::Exec(exec)
                if exec.environment.get("API_KEY").map(String::as_str) == Some("top-secret")
                    && exec.mounts == vec![SupervisorMount {
                        tag: "gatehouse-mount-0".to_owned(),
                        target: "/workspace".to_owned(),
                        is_read_only: false,
                    }]
        )
    }));

    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"guest-stdout\n"
    );
    assert_eq!(
        process.read_stderr().await.unwrap().unwrap().as_ref(),
        b"guest-stderr\n"
    );
    process.write_stdin(b"ping").await.unwrap();
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"ping"
    );
    assert_eq!(
        backend.inspect(process.id()).await.unwrap(),
        ProcessInspection::Running
    );
    process.close_stdin().await.unwrap();
    let exit = process.wait().await.unwrap();
    assert!(exit.is_success);
    assert_eq!(exit.code, Some(0));

    backend.destroy(process.id()).await.unwrap();
    assert!(!Path::new(&artifact_dir).exists());
    assert!(
        !tmp.path()
            .join("sockets")
            .join(format!("{domain_name}.sock"))
            .exists()
    );
    assert_eq!(
        backend.inspect(process.id()).await.unwrap(),
        ProcessInspection::Missing
    );
}

#[tokio::test]
async fn vm_disk_mode_verifies_blob_sha256_size_and_handles_local_overlay() {
    let tmp = tempfile::tempdir().unwrap();
    let base_disk = tmp.path().join("base.qcow2");
    fs::write(&base_disk, b"base-image").unwrap();

    // 1. Local base disk overlay mode.
    let local_cfg = LibvirtBackendConfig {
        connection_uri: "qemu:///session".to_owned(),
        state_directory: tmp.path().join("state-local"),
        network: "default".to_owned(),
        nwfilter: None,
        is_network_isolation_enabled: false,
        is_guest_pty_enabled: true,
        is_port_forward_enabled: true,
        image_source: ImageSourceMode::VmDisk {
            base_disk_image: Some(base_disk),
            default_disk_blob: None,
        },
        supervisor_transport: SupervisorTransport::VirtioSerial {
            socket_directory: tmp.path().join("socks-local"),
        },
        defaults: DomainDefaults::default(),
        tools: ToolPaths::default(),
    };
    let hv_local = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_local = Arc::new(Mutex::new(MockSupervisorState::default()));
    let backend_local = LibvirtBackend::with_deps(
        local_cfg,
        Arc::new(MockRunner::new(Arc::clone(&hv_local))),
        Arc::new(MockSupervisorConnector { state: sup_local }),
    )
    .unwrap();
    let mut disk_spec = sample_spec();
    disk_spec.container_image = None;
    let proc_local = backend_local.spawn(disk_spec).await.unwrap();
    let PersistedRuntimeIdentity::LibvirtDomain { artifact_dir, .. } =
        proc_local.persisted_identity()
    else {
        panic!("expected LibvirtDomain");
    };
    assert!(Path::new(&artifact_dir).join("session.qcow2").is_file());
    assert!(Path::new(&artifact_dir).join("seed.iso").is_file());
    assert!(!Path::new(&artifact_dir).join("user-data").exists());
    assert!(!Path::new(&artifact_dir).join("meta-data").exists());
    backend_local.destroy(proc_local.id()).await.unwrap();

    // 2. OCI raw disk blob with verified SHA-256 succeeds; wrong SHA-256 fails closed.
    let raw_payload = b"verified-raw-disk-blob".to_vec();
    let blob_hex = hex::encode(Sha256::digest(&raw_payload));
    let blob_cfg = LibvirtBackendConfig {
        connection_uri: "qemu:///system".to_owned(),
        state_directory: tmp.path().join("state-blob"),
        network: "default".to_owned(),
        nwfilter: None,
        is_network_isolation_enabled: false,
        is_guest_pty_enabled: true,
        is_port_forward_enabled: true,
        image_source: ImageSourceMode::VmDisk {
            base_disk_image: None,
            default_disk_blob: Some(pinned_image_with_digest(&blob_hex)),
        },
        supervisor_transport: SupervisorTransport::Vsock,
        defaults: DomainDefaults::default(),
        tools: ToolPaths::default(),
    };
    let hv_blob = Arc::new(Mutex::new(MockHypervisorState {
        raw_blob_payload: Some(raw_payload),
        ..Default::default()
    }));
    let sup_blob = Arc::new(Mutex::new(MockSupervisorState {
        support_vsock: true,
        ..Default::default()
    }));
    let backend_blob = LibvirtBackend::with_deps(
        blob_cfg,
        Arc::new(MockRunner::new(Arc::clone(&hv_blob))),
        Arc::new(MockSupervisorConnector { state: sup_blob }),
    )
    .unwrap();
    let mut blob_spec = sample_spec();
    blob_spec.container_image = None;
    let proc_blob = backend_blob.spawn(blob_spec).await.unwrap();
    proc_blob.signal(ProcessSignal::Terminate).await.unwrap();
    assert_eq!(proc_blob.wait().await.unwrap().signal, Some(15));
    assert!(matches!(
        proc_blob.signal(ProcessSignal::Suspend).await,
        Err(RuntimeError::Unsupported(_))
    ));
    backend_blob.destroy(proc_blob.id()).await.unwrap();

    // Wrong blob SHA-256 fails closed and leaves no disk.
    let mut bad_blob_spec = sample_spec();
    bad_blob_spec.container_image = Some(pinned_image('f'));
    assert!(backend_blob.spawn(bad_blob_spec).await.is_err());
}

#[tokio::test]
async fn mismatched_guest_uuid_never_receives_exec_secrets_and_rolls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let config = sample_oci_config(tmp.path());
    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState {
        override_ready_uuid: Some(Uuid::nil()),
        ..Default::default()
    }));
    let backend = LibvirtBackend::with_deps(
        config.clone(),
        Arc::new(MockRunner::new(Arc::clone(&hv_state))),
        Arc::new(MockSupervisorConnector {
            state: Arc::clone(&sup_state),
        }),
    )
    .unwrap();

    let err = backend.spawn(sample_spec()).await.err().unwrap();
    assert!(err.to_string().contains("UUID"));
    // Guest failed UUID proof so host NEVER sent Exec or any secret over the channel.
    assert_eq!(
        sup_state.lock().await.requests,
        Vec::<SupervisorRequest>::new()
    );
    assert!(hv_state.lock().await.domains.is_empty());
    let entries: Vec<_> = fs::read_dir(&config.state_directory)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(entries.is_empty());
}

#[tokio::test]
async fn kill_does_not_hang_on_stalled_writer_and_destroy_handles_not_running_race() {
    let tmp = tempfile::tempdir().unwrap();
    let config = sample_oci_config(tmp.path());
    let hv_state = Arc::new(Mutex::new(MockHypervisorState {
        simulate_destroy_not_running: true,
        ..Default::default()
    }));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState {
        stall_stdin_writes: true,
        ..Default::default()
    }));
    let backend = LibvirtBackend::with_deps(
        config,
        Arc::new(MockRunner::new(Arc::clone(&hv_state))),
        Arc::new(MockSupervisorConnector { state: sup_state }),
    )
    .unwrap();

    let process = backend.spawn(sample_spec()).await.unwrap();
    let PersistedRuntimeIdentity::LibvirtDomain {
        domain_name,
        artifact_dir,
        ..
    } = process.persisted_identity()
    else {
        panic!("expected LibvirtDomain");
    };
    hv_state
        .lock()
        .await
        .domains
        .get_mut(&domain_name)
        .unwrap()
        .persistent = true;

    // Occupy writer lock with a stalled write_stdin; Kill must still return immediately.
    let writer_proc = Arc::clone(&process);
    let stalled = tokio::spawn(async move {
        let _ = writer_proc.write_stdin(b"blocked").await;
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    tokio::time::timeout(Duration::from_secs(2), process.signal(ProcessSignal::Kill))
        .await
        .expect("Kill must not block on stalled writer")
        .unwrap();
    stalled.abort();

    // Even when `virsh destroy` hits "domain is not running", destroy still undefines and cleans artifacts.
    backend.destroy(process.id()).await.unwrap();
    assert!(hv_state.lock().await.domains.is_empty());
    assert!(!Path::new(&artifact_dir).exists());
}

#[tokio::test]
async fn cancelled_spawn_triggers_detached_vm_and_artifact_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let config = sample_oci_config(tmp.path());
    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let connected = Arc::new(Notify::new());
    let sup_state = Arc::new(Mutex::new(MockSupervisorState {
        delay_ready: Some(Duration::from_secs(10)),
        connected_notify: Some(Arc::clone(&connected)),
        ..Default::default()
    }));
    let backend = Arc::new(
        LibvirtBackend::with_deps(
            config.clone(),
            Arc::new(MockRunner::new(Arc::clone(&hv_state))),
            Arc::new(MockSupervisorConnector { state: sup_state }),
        )
        .unwrap(),
    );

    // Wait until the VM is created and waiting on Ready, then drop the spawn future.
    let mut spawn_fut = backend.spawn(sample_spec());
    tokio::select! {
        _ = &mut spawn_fut => panic!("spawn should still be waiting on Ready"),
        () = connected.notified() => {}
    }
    assert_eq!(hv_state.lock().await.domains.len(), 1);
    drop(spawn_fut);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let domains_empty = hv_state.lock().await.domains.is_empty();
        let entries_empty = fs::read_dir(&config.state_directory)
            .unwrap()
            .next()
            .is_none();
        if domains_empty && entries_empty {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "detached rollback did not clean up cancelled spawn"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn reconcile_skips_mismatched_uuid_and_terminates_verified_orphan() {
    let tmp = tempfile::tempdir().unwrap();
    let config = sample_oci_config(tmp.path());
    fs::create_dir_all(&config.state_directory).unwrap();
    fs::create_dir_all(tmp.path().join("sockets")).unwrap();

    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState::default()));
    let backend = LibvirtBackend::with_deps(
        config.clone(),
        Arc::new(MockRunner::new(Arc::clone(&hv_state))),
        Arc::new(MockSupervisorConnector { state: sup_state }),
    )
    .unwrap();

    let reused_name = "gatehouse-reused111";
    let expected_uuid = Uuid::now_v7();
    let different_uuid = Uuid::now_v7();
    let reused_dir = config.state_directory.join(reused_name);
    fs::create_dir_all(&reused_dir).unwrap();
    hv_state.lock().await.domains.insert(
        reused_name.to_owned(),
        MockDomain {
            uuid: different_uuid,
            state: "running".to_owned(),
            persistent: true,
        },
    );
    let outcome = backend
        .reconcile_runtime(
            &RuntimeProcessId::parse(format!("libvirt:{reused_name}")).unwrap(),
            &PersistedRuntimeIdentity::LibvirtDomain {
                domain_name: reused_name.to_owned(),
                domain_uuid: expected_uuid.to_string(),
                artifact_dir: reused_dir.to_string_lossy().into_owned(),
                nwfilter_name: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome, RuntimeReconcileOutcome::SkippedUnverified);
    assert!(hv_state.lock().await.domains.contains_key(reused_name));
    assert!(reused_dir.exists());

    let orphan_name = "gatehouse-orphan222";
    let orphan_uuid = Uuid::now_v7();
    let orphan_dir = config.state_directory.join(orphan_name);
    let orphan_sock = tmp
        .path()
        .join("sockets")
        .join(format!("{orphan_name}.sock"));
    fs::create_dir_all(&orphan_dir).unwrap();
    fs::write(&orphan_sock, b"sock").unwrap();
    hv_state.lock().await.domains.insert(
        orphan_name.to_owned(),
        MockDomain {
            uuid: orphan_uuid,
            state: "running".to_owned(),
            persistent: true,
        },
    );
    let outcome = backend
        .reconcile_runtime(
            &RuntimeProcessId::parse(format!("libvirt:{orphan_name}")).unwrap(),
            &PersistedRuntimeIdentity::LibvirtDomain {
                domain_name: orphan_name.to_owned(),
                domain_uuid: orphan_uuid.to_string(),
                artifact_dir: orphan_dir.to_string_lossy().into_owned(),
                nwfilter_name: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome, RuntimeReconcileOutcome::Terminated);
    assert!(!hv_state.lock().await.domains.contains_key(orphan_name));
    assert!(!orphan_dir.exists());
    assert!(!orphan_sock.exists());
}

#[tokio::test]
async fn reconcile_cleans_stale_artifacts_and_rejects_escaped_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let config = sample_oci_config(tmp.path());
    fs::create_dir_all(&config.state_directory).unwrap();

    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState::default()));
    let backend = LibvirtBackend::with_deps(
        config.clone(),
        Arc::new(MockRunner::new(hv_state)),
        Arc::new(MockSupervisorConnector { state: sup_state }),
    )
    .unwrap();

    let stale_name = "gatehouse-stale333";
    let stale_dir = config.state_directory.join(stale_name);
    fs::create_dir_all(&stale_dir).unwrap();
    let outcome = backend
        .reconcile_runtime(
            &RuntimeProcessId::parse(format!("libvirt:{stale_name}")).unwrap(),
            &PersistedRuntimeIdentity::LibvirtDomain {
                domain_name: stale_name.to_owned(),
                domain_uuid: Uuid::now_v7().to_string(),
                artifact_dir: stale_dir.to_string_lossy().into_owned(),
                nwfilter_name: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome, RuntimeReconcileOutcome::AlreadyExited);
    assert!(!stale_dir.exists());

    assert!(
        backend
            .reconcile_runtime(
                &RuntimeProcessId::parse(format!("libvirt:{stale_name}")).unwrap(),
                &PersistedRuntimeIdentity::LibvirtDomain {
                    domain_name: stale_name.to_owned(),
                    domain_uuid: Uuid::now_v7().to_string(),
                    artifact_dir: "/etc/gatehouse-escape".to_owned(),
                    nwfilter_name: None,
                },
            )
            .await
            .is_err()
    );
}

#[test]
fn ensure_supported_fails_closed_on_unadvertised_capabilities_ports_pids_groups_and_mounts() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = sample_oci_config(tmp.path());
    cfg.is_guest_pty_enabled = false;
    cfg.is_port_forward_enabled = false;
    let backend = LibvirtBackend::new(cfg).unwrap();

    let mut ok_spec = sample_spec();
    ok_spec
        .required_capabilities
        .insert(RuntimeCapability::ProcessExecution);
    ok_spec
        .required_capabilities
        .insert(RuntimeCapability::IndependentTermination);
    ok_spec
        .required_capabilities
        .insert(RuntimeCapability::ResourceLimits);
    backend.ensure_supported(&ok_spec).unwrap();

    for cap in [
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::TlsInterception,
        RuntimeCapability::Pty,
        RuntimeCapability::NetworkIsolation,
        RuntimeCapability::DurableReattachment,
    ] {
        let mut bad = sample_spec();
        bad.required_capabilities.insert(cap);
        assert!(matches!(
            backend.ensure_supported(&bad),
            Err(RuntimeError::Unsupported(_))
        ));
    }

    // Published ports fail closed even with Outbound networking.
    let mut bad_ports = sample_spec();
    bad_ports.network = NetworkPolicy::Outbound;
    bad_ports.published_ports.push(PublishedPort {
        name: "opencode-http".to_owned(),
        container_port: 4096,
    });
    assert!(matches!(
        backend.ensure_supported(&bad_ports),
        Err(RuntimeError::Unsupported(_))
    ));

    // PID limits fail closed.
    let mut bad_pids = sample_spec();
    bad_pids.resource_limits.pids = Some(256);
    assert!(matches!(
        backend.ensure_supported(&bad_pids),
        Err(RuntimeError::Unsupported(_))
    ));

    // Supplementary groups (including GID 0) fail closed.
    let mut bad_groups = sample_spec();
    bad_groups.identity = RuntimeIdentity::Unix {
        uid: 10_001,
        gid: 10_001,
        supplementary_groups: vec![0],
    };
    assert!(matches!(
        backend.ensure_supported(&bad_groups),
        Err(RuntimeError::Unsupported(_))
    ));

    // Forbidden mount source fails closed in ensure_supported (before spawn).
    let mut bad_mount = sample_spec();
    bad_mount.mounts.push(Mount {
        source: PathBuf::from("/run"),
        target: PathBuf::from("/workspace"),
        is_read_only: false,
    });
    assert!(backend.ensure_supported(&bad_mount).is_err());

    let mut loopback = sample_spec();
    loopback.network = NetworkPolicy::Loopback;
    assert!(matches!(
        backend.ensure_supported(&loopback),
        Err(RuntimeError::Unsupported(_))
    ));

    let mut root_spec = sample_spec();
    root_spec.identity = RuntimeIdentity::Unix {
        uid: 0,
        gid: 0,
        supplementary_groups: Vec::new(),
    };
    assert!(backend.ensure_supported(&root_spec).is_err());
}

#[test]
fn supervisor_debug_redacts_secrets_and_auth_files() {
    let mut spec = sample_spec();
    spec.auth_files.push(HarnessAuthFile {
        harness: HarnessKind::Claude,
        content: SecretString::new(
            r#"{"claudeAiOauth":{"accessToken":"super-secret-oauth-token","scopes":["user:inference"]}}"#,
        ),
    });
    let exec = SupervisorExecSpec::from_launch_spec(&spec).unwrap();
    let req = SupervisorRequest::Exec(exec);
    let rendered = format!("{req:?}");
    assert!(!rendered.contains("top-secret"));
    assert!(!rendered.contains("super-secret-oauth-token"));
    assert!(rendered.contains("[REDACTED]"));
}

#[tokio::test]
async fn unix_supervisor_connector_skips_blank_lines_rejects_oversized_and_vsock() {
    let tmp = tempfile::tempdir().unwrap();
    let socket_path = tmp.path().join("supervisor.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();
    let uuid = Uuid::now_v7();

    let connector = UnixSupervisorConnector;
    assert!(matches!(
        connector
            .connect(&SupervisorEndpoint::Vsock { cid: 5, port: 5252 }, uuid)
            .await,
        Err(RuntimeError::Unsupported(_))
    ));

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read_half, mut write_half) = stream.into_split();
        let ready = serde_json::to_string(&SupervisorEvent::Ready {
            domain_uuid: uuid.to_string(),
            capabilities: vec![],
        })
        .unwrap();
        // Leading blank lines must be skipped rather than treated as EOF.
        write_half
            .write_all(format!("\n\r\n{ready}\n").as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let req: SupervisorRequest = serde_json::from_str(&line).unwrap();
        assert!(matches!(req, SupervisorRequest::CloseStdin));
        // Oversized frame must return OutputTooLarge.
        let oversized = format!("{}\n", "x".repeat(300_000));
        let _ = write_half.write_all(oversized.as_bytes()).await;
    });

    let mut client = connector
        .connect(&SupervisorEndpoint::VirtioSerial { socket_path }, uuid)
        .await
        .unwrap();
    let event = client.reader.recv_event().await.unwrap().unwrap();
    assert_eq!(
        event,
        SupervisorEvent::Ready {
            domain_uuid: uuid.to_string(),
            capabilities: vec![],
        }
    );
    client
        .writer
        .send_request(&SupervisorRequest::CloseStdin)
        .await
        .unwrap();
    assert!(matches!(
        client.reader.recv_event().await,
        Err(RuntimeError::OutputTooLarge)
    ));
    server.await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn libvirt_nwfilter_pty_and_portforward_round_trip() {
    use orch_runtime::{NetworkIsolationSpec, PtySpec};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    // 1. Generated nwfilter XML includes inbound ESTABLISHED,RELATED return rules and IPv6 NDP before drop.
    let iso_v6 = NetworkIsolationSpec {
        session_key: "sess-lv".into(),
        proxy_address: SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1)),
            8080,
        ),
        dns_servers: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 53))],
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9)),
            8443,
        )],
    };
    let xml =
        crate::nwfilter::LibvirtNwFilterEnforcer::build_filter_xml("gatehouse-nwf-abc123", &iso_v6)
            .unwrap();
    assert!(xml.contains("direction='in'"));
    assert!(xml.contains("state='ESTABLISHED,RELATED'"));
    assert!(xml.contains("icmpv6 type='135'"));
    assert!(xml.contains("<rule action='drop' direction='inout' priority='1000'><all/></rule>"));

    // 2. End-to-end spawn with verified nwfilter, proxy_ca_pem, guest PTY, and loopback port forwarding.
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = sample_oci_config(tmp.path());
    cfg.is_network_isolation_enabled = true;
    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState::default()));
    let backend = LibvirtBackend::with_deps(
        cfg,
        Arc::new(MockRunner::new(Arc::clone(&hv_state))),
        Arc::new(MockSupervisorConnector {
            state: Arc::clone(&sup_state),
        }),
    )
    .unwrap();
    assert!(backend.verify_network_isolation().await.unwrap());
    assert!(
        backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );
    assert!(backend.capabilities().contains(&RuntimeCapability::Pty));

    let mut spec = sample_spec();
    spec.network = NetworkPolicy::Policy;
    spec.network_isolation = Some(iso_v6);
    spec.proxy_ca_pem = Some("-----BEGIN CERTIFICATE-----\nLV\n-----END CERTIFICATE-----\n".into());
    spec.published_ports.push(PublishedPort {
        name: "opencode-http".into(),
        container_port: 4096,
    });
    let process = backend.spawn(spec).await.unwrap();
    let PersistedRuntimeIdentity::LibvirtDomain {
        nwfilter_name: Some(filter_name),
        ..
    } = process.persisted_identity()
    else {
        panic!("expected managed nwfilter_name in persisted identity");
    };
    assert!(filter_name.starts_with("gatehouse-nwf-"));
    assert!(
        hv_state
            .lock()
            .await
            .last_xml
            .as_deref()
            .unwrap()
            .contains(&format!(r#"<filterref filter="{filter_name}"/>"#))
    );

    // Test guest PTY over virtio-serial mux.
    let pty = backend
        .spawn_pty(PtySpec {
            process_id: process.id().clone(),
            working_directory: "/workspace".into(),
            home_directory: "/home/agent".into(),
            identity: RuntimeIdentity::Unix {
                uid: 10_001,
                gid: 10_001,
                supplementary_groups: vec![],
            },
            columns: 80,
            rows: 24,
            command: None,
        })
        .await
        .unwrap();
    pty.write(b"hello-lv\n").await.unwrap();
    assert_eq!(pty.read().await.unwrap().unwrap().as_ref(), b"hello-lv\n");
    pty.resize(120, 40).await.unwrap();
    pty.close().await.unwrap();

    // Test loopback port forward over virtio-serial mux.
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

    // Verify destroy runs virsh destroy strictly before nwfilter-undefine.
    backend.destroy(process.id()).await.unwrap();
    let calls = hv_state.lock().await.calls.clone();
    let destroy_idx = calls
        .iter()
        .position(|call| call.program == "virsh" && call.args.iter().any(|s| s == "destroy"))
        .unwrap();
    let undefine_nwf_idx = calls
        .iter()
        .position(|call| {
            call.program == "virsh" && call.args.iter().any(|s| s == "nwfilter-undefine")
        })
        .unwrap();
    assert!(destroy_idx < undefine_nwf_idx);
}

#[tokio::test]
async fn libvirt_portforward_teardown_completes_promptly_and_untracked_destroy_undefines_nwfilter()
{
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = sample_oci_config(tmp.path());
    cfg.is_network_isolation_enabled = true;
    let hv_state = Arc::new(Mutex::new(MockHypervisorState::default()));
    let sup_state = Arc::new(Mutex::new(MockSupervisorState::default()));
    let backend = LibvirtBackend::with_deps(
        cfg,
        Arc::new(MockRunner::new(Arc::clone(&hv_state))),
        Arc::new(MockSupervisorConnector {
            state: Arc::clone(&sup_state),
        }),
    )
    .unwrap();
    let mut spec = sample_spec();
    spec.published_ports.push(PublishedPort {
        name: "opencode-http".into(),
        container_port: 4096,
    });
    let process = backend.spawn(spec).await.unwrap();

    // Open an active TCP stream without sending anything, then destroy the domain.
    let _active_tcp = tokio::net::TcpStream::connect(process.endpoints()[0].address)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), backend.destroy(process.id()))
        .await
        .expect("destroy with active port-forwarded TCP connection must not hang")
        .unwrap();

    // Untracked destroy must derive gatehouse-nwf-<short> and invoke nwfilter-undefine.
    hv_state.lock().await.calls.clear();
    let untracked = RuntimeProcessId::parse("libvirt:gatehouse-untracked01").unwrap();
    backend.destroy(&untracked).await.unwrap();
    let calls = hv_state.lock().await.calls.clone();
    assert!(calls.iter().any(|call| {
        call.program == "virsh"
            && call.args.iter().any(|s| s == "nwfilter-undefine")
            && call.args.iter().any(|s| s == "gatehouse-nwf-untracked01")
    }));
}
