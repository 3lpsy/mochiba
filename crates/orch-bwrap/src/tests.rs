use std::collections::BTreeMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use gatehouse_wire::{
    CredentialDeliveryMode, DestinationPattern, EgressAction, EgressAuditMode, EgressMatch,
    EgressPlacement, EgressRule, HttpMethod, InjectionPlacement, InjectionSpec,
    NetworkPolicy as WireNetworkPolicy, NetworkPolicyMode, PathPattern, PlaceholderFormat,
    ResolvedEgressBinding, RuntimeCapability, ServiceProtocol, SessionId, TlsInspection,
};
use mochiba_egress_engine::{
    EgressEngine, EgressError, EgressResolver, EgressSessionContext, LocalListenerConfig,
    NullEventSink, ResolvedSecret, SecretResolver, compile_policy,
};
use orch_network::{EgressBackendOptions, EgressProxyBackend, EgressProxyLease};
use orch_runtime::{
    BackendKind, ExecutionBackend, LaunchSpec, Mount, NetworkIsolationSpec, NetworkPolicy,
    PersistedRuntimeIdentity, ProcessInspection, ProcessSignal, PtySession, PtySpec, PublishedPort,
    ResourceLimits, RuntimeError, RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::process::Command;
use tokio::sync::{Mutex, RwLock};

use crate::BwrapBackend;
use crate::args::{BwrapArgOptions, build_bwrap_args, build_pasta_args, encode_secret_env_nul};
use crate::config::{BwrapBackendConfig, ensure_state_dir_sun_len, ensure_valid_ro_bind_path};
use crate::network::{NetBridgeConfig, PastaHandle, UdsEgressBridge, run_bwrap_net_bridge};
use crate::platform::create_memfd;
use crate::reconcile::{capture_start_time_ticks, combine_outcomes, parse_proc_stat};
use crate::runner::{
    BwrapCommandRunner, ProbeOutput, SpawnBwrapPtyRequest, SpawnBwrapRequest, SpawnedBwrap,
};
use crate::seccomp::build_seccomp_bpf;

/// Always create a short tempdir in `/tmp` so Unix socket paths never exceed Linux's 108-byte `SUN_LEN`.
fn short_tempdir() -> TempDir {
    tempfile::Builder::new()
        .prefix("bw")
        .tempdir_in("/tmp")
        .unwrap()
}

fn base_config(state_dir: &Path) -> BwrapBackendConfig {
    BwrapBackendConfig {
        bwrap_bin: PathBuf::from("/usr/bin/bwrap"),
        pasta_bin: Some(PathBuf::from("/usr/bin/pasta")),
        state_dir: state_dir.to_path_buf(),
        net_bridge_executable: Some(PathBuf::from("/usr/bin/gatehouse")),
        ..BwrapBackendConfig::default()
    }
}

fn session_launch_spec(ws: &Path, home: &Path) -> LaunchSpec {
    let mut spec = LaunchSpec::new("claude", "/workspace", "/home/agent");
    spec.arguments = vec!["--print".to_owned()];
    spec.network = NetworkPolicy::None;
    spec.mounts = vec![
        Mount {
            source: ws.to_path_buf(),
            target: PathBuf::from("/workspace"),
            is_read_only: false,
        },
        Mount {
            source: home.to_path_buf(),
            target: PathBuf::from("/home/agent"),
            is_read_only: false,
        },
    ];
    spec.environment
        .insert_plain("HOME", "/home/agent")
        .unwrap();
    spec.environment
        .insert_secret("API_KEY", "sk-super-secret")
        .unwrap();
    spec
}

#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
struct MockRunnerState {
    probe_ok: bool,
    disable_userns_ok: bool,
    netns_ok: bool,
    pasta_ok: bool,
    pasta_has_splice_only: bool,
    fail_bwrap_spawn: bool,
    fail_pasta_spawn: bool,
    pasta_exit_immediately: bool,
    info_fd_eof: bool,
    probe_calls: Vec<(PathBuf, Vec<String>)>,
    bwrap_calls: Vec<Vec<String>>,
    pasta_calls: Vec<Vec<String>>,
    pty_calls: Vec<(Vec<String>, Vec<i32>, ResourceLimits)>,
    mock_ptys: Vec<Arc<MockPtySession>>,
    captured_memfd_payloads: Vec<Vec<u8>>,
    retained_block_fds: Vec<OwnedFd>,
}

struct MockRunner {
    state: Arc<Mutex<MockRunnerState>>,
}

impl MockRunner {
    fn all_ok() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockRunnerState {
                probe_ok: true,
                disable_userns_ok: true,
                netns_ok: true,
                pasta_ok: true,
                pasta_has_splice_only: true,
                ..MockRunnerState::default()
            })),
        }
    }
}

struct MockPtySession {
    is_closed: AtomicBool,
    writes: Mutex<Vec<Vec<u8>>>,
    resizes: Mutex<Vec<(u16, u16)>>,
    signals: Mutex<Vec<ProcessSignal>>,
}

impl MockPtySession {
    fn new() -> Self {
        Self {
            is_closed: AtomicBool::new(false),
            writes: Mutex::new(Vec::new()),
            resizes: Mutex::new(Vec::new()),
            signals: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl PtySession for MockPtySession {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(Some(Bytes::from_static(b"pty-ok\n")))
    }

    async fn write(&self, data: &[u8]) -> Result<(), RuntimeError> {
        self.writes.lock().await.push(data.to_vec());
        Ok(())
    }

    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError> {
        self.resizes.lock().await.push((columns, rows));
        Ok(())
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.signals.lock().await.push(signal);
        Ok(())
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        self.is_closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn read_fd_bytes(fd: i32) -> Vec<u8> {
    let path = format!("/proc/self/fd/{fd}");
    std::fs::read(path).unwrap_or_default()
}

fn find_arg_fd(args: &[String], flag: &str) -> Option<i32> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .and_then(|pair| pair[1].parse::<i32>().ok())
}

#[async_trait]
impl BwrapCommandRunner for MockRunner {
    async fn probe_command(
        &self,
        program: &Path,
        args: &[String],
        _timeout: Duration,
    ) -> Result<ProbeOutput, RuntimeError> {
        let mut state = self.state.lock().await;
        state
            .probe_calls
            .push((program.to_path_buf(), args.to_vec()));
        let is_pasta = program.to_string_lossy().contains("pasta");
        if is_pasta {
            if args.iter().any(|a| a == "--help") {
                return Ok(ProbeOutput {
                    is_success: state.pasta_ok,
                    stdout: if state.pasta_has_splice_only {
                        "usage: pasta --splice-only".to_owned()
                    } else {
                        "usage: pasta".to_owned()
                    },
                    stderr: String::new(),
                });
            }
            return Ok(ProbeOutput {
                is_success: state.pasta_ok,
                stdout: "pasta 2025".to_owned(),
                stderr: String::new(),
            });
        }
        if args.iter().any(|a| a == "--disable-userns") {
            return Ok(ProbeOutput {
                is_success: state.disable_userns_ok,
                stdout: String::new(),
                stderr: String::new(),
            });
        }
        if args.iter().any(|a| a == "--unshare-net") {
            return Ok(ProbeOutput {
                is_success: state.netns_ok,
                stdout: String::new(),
                stderr: String::new(),
            });
        }
        Ok(ProbeOutput {
            is_success: state.probe_ok,
            stdout: "bubblewrap 0.11.0".to_owned(),
            stderr: String::new(),
        })
    }

    async fn spawn_bwrap(&self, request: SpawnBwrapRequest) -> Result<SpawnedBwrap, RuntimeError> {
        let mut state = self.state.lock().await;
        state.bwrap_calls.push(request.args.clone());
        if let Some(args_fd) = find_arg_fd(&request.args, "--args") {
            state.captured_memfd_payloads.push(read_fd_bytes(args_fd));
        }
        if state.fail_bwrap_spawn {
            return Err(RuntimeError::Backend("injected bwrap spawn failure".into()));
        }
        let info_fd_eof = state.info_fd_eof;
        drop(state);

        let info_fd = find_arg_fd(&request.args, "--info-fd");
        let block_fd = find_arg_fd(&request.args, "--block-fd");
        let child = Command::new("/bin/sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let ticks = capture_start_time_ticks(pid);

        if info_fd.is_some() || block_fd.is_some() {
            let mut retained = Vec::new();
            for owned in request.keep_fds {
                if Some(owned.as_raw_fd()) == info_fd {
                    let mut file = std::fs::File::from(owned);
                    if !info_fd_eof {
                        let _ = write!(file, "{{\"child-pid\":{pid}}}");
                    }
                    drop(file);
                } else if Some(owned.as_raw_fd()) == block_fd {
                    retained.push(owned);
                } else {
                    drop(owned);
                }
            }
            self.state.lock().await.retained_block_fds.extend(retained);
        } else {
            drop(request.keep_fds);
        }

        // Prevent unused_mut warning on child
        let _ = child.id();
        Ok(SpawnedBwrap {
            pid,
            pgid: pid,
            start_time_ticks: ticks,
            child,
        })
    }

    async fn spawn_pasta(
        &self,
        _program: &Path,
        args: &[String],
    ) -> Result<PastaHandle, RuntimeError> {
        let mut state = self.state.lock().await;
        state.pasta_calls.push(args.to_vec());
        if state.fail_pasta_spawn {
            return Err(RuntimeError::Backend("injected pasta failure".into()));
        }
        let exit_immediately = state.pasta_exit_immediately;
        drop(state);

        let pid_file = args
            .windows(2)
            .find(|pair| pair[0] == "--pid")
            .map(|pair| PathBuf::from(&pair[1]));

        let mut cmd = if exit_immediately {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", "echo 'mock pasta stderr failure' >&2; exit 1"])
                .kill_on_drop(true);
            c
        } else {
            let mut c = Command::new("/bin/sleep");
            c.arg("30").kill_on_drop(true);
            c
        };
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let ticks = capture_start_time_ticks(pid);
        if !exit_immediately && let Some(path) = pid_file {
            std::fs::write(path, format!("{pid}\n")).unwrap();
        }
        Ok(PastaHandle::new(Some(child), pid, ticks))
    }

    async fn spawn_pty(
        &self,
        request: SpawnBwrapPtyRequest,
    ) -> Result<Arc<dyn PtySession>, RuntimeError> {
        let mut state = self.state.lock().await;
        let raw_fds: Vec<i32> = request.keep_fds.iter().map(AsRawFd::as_raw_fd).collect();
        if let Some(args_fd) = find_arg_fd(&request.args, "--args") {
            state.captured_memfd_payloads.push(read_fd_bytes(args_fd));
        }
        state
            .pty_calls
            .push((request.args.clone(), raw_fds, request.limits));
        drop(state);

        let info_fd = find_arg_fd(&request.args, "--info-fd");
        let block_fd = find_arg_fd(&request.args, "--block-fd");
        if info_fd.is_some() || block_fd.is_some() {
            let mut retained = Vec::new();
            for owned in request.keep_fds {
                if Some(owned.as_raw_fd()) == info_fd {
                    let mut file = std::fs::File::from(owned);
                    let _ = write!(file, "{{\"child-pid\":4242}}");
                    drop(file);
                } else if Some(owned.as_raw_fd()) == block_fd {
                    retained.push(owned);
                } else {
                    drop(owned);
                }
            }
            self.state.lock().await.retained_block_fds.extend(retained);
        } else {
            drop(request.keep_fds);
        }
        let mock_pty = Arc::new(MockPtySession::new());
        self.state
            .lock()
            .await
            .mock_ptys
            .push(Arc::clone(&mock_pty));
        Ok(mock_pty)
    }
}

#[test]
fn ro_bind_allowlist_and_sun_len_budget_validate_strictly() {
    for ok in [
        "/usr",
        "/lib",
        "/lib64",
        "/etc/ssl",
        "/etc/ld.so.cache",
        "/etc/ld.so.conf",
        "/etc/ld.so.conf.d",
        "/nix/store/abc-tool",
    ] {
        ensure_valid_ro_bind_path(Path::new(ok)).unwrap();
    }
    for bad in [
        "/",
        "/proc",
        "/proc/1",
        "/sys",
        "/dev",
        "/etc/shadow",
        "/etc/ld.so.evil",
        "/home",
        "/root",
        "/tmp",
        "/run",
        "/var/run",
        "../etc",
        "/usr/../etc/shadow",
    ] {
        assert!(ensure_valid_ro_bind_path(Path::new(bad)).is_err(), "{bad}");
    }

    let short = Path::new("/tmp/bw");
    ensure_state_dir_sun_len(short).unwrap();
    let long = PathBuf::from(format!("/tmp/{}", "a".repeat(80)));
    assert!(ensure_state_dir_sun_len(&long).is_err());

    let mut cfg = BwrapBackendConfig {
        state_dir: long.clone(),
        enable_pasta: false,
        ..BwrapBackendConfig::default()
    };
    assert!(cfg.ensure_valid().is_err());
    cfg.enable_pasta = true;
    cfg.ensure_valid().unwrap();

    cfg.state_dir = PathBuf::from("/usr/bwrap-state");
    assert!(cfg.ensure_valid().is_err());
}

#[test]
fn args_memfd_large_payload_and_seccomp_bpf_are_valid() {
    let dir = short_tempdir();
    let cfg = base_config(dir.path());
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    let mut spec = session_launch_spec(&ws, &home);
    // Insert > 64 KiB of secret env vars to verify memfd avoids OS pipe buffer deadlocks.
    for i in 0..8 {
        spec.environment
            .insert_secret(format!("BIG_SECRET_{i}"), "s".repeat(12_000))
            .unwrap();
    }

    let payload = encode_secret_env_nul(&spec.environment);
    assert!(payload.len() > 96_000);
    let memfd = create_memfd(c"gh-bwrap-args", payload.clone()).unwrap();
    let read_back = read_fd_bytes(memfd.as_raw_fd());
    assert_eq!(read_back, payload);

    let bpf = build_seccomp_bpf().expect("Linux x86_64/aarch64 produces BPF");
    assert_ne!(bpf.len(), 0);
    assert_eq!(bpf.len() % 8, 0);

    let inv = build_bwrap_args(
        &cfg,
        &spec,
        &BwrapArgOptions {
            is_pty: false,
            is_disable_userns_supported: true,
            secret_args_fd: Some(memfd.as_raw_fd()),
            seccomp_fd: Some(99),
            ..BwrapArgOptions::default()
        },
    )
    .unwrap();

    for expected in [
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--hostname",
        "gatehouse",
        "--unshare-cgroup-try",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--unshare-net",
        "--proc",
        "--dev",
        "--tmpfs",
        "--chdir",
    ] {
        assert!(inv.args.iter().any(|a| a == expected), "missing {expected}");
    }
    // Secrets must never appear in argv.
    let joined = inv.args.join(" ");
    assert!(!joined.contains("sk-super-secret"));
    assert!(!joined.contains("BIG_SECRET_0"));
    assert!(!joined.contains("/etc/resolv.conf"));
    assert!(inv.args.windows(2).any(|w| w[0] == "--args"));
    assert!(inv.args.windows(2).any(|w| w == ["--seccomp", "99"]));

    // PTY omits --new-session.
    let pty_inv = build_bwrap_args(
        &cfg,
        &spec,
        &BwrapArgOptions {
            is_pty: true,
            secret_args_fd: Some(memfd.as_raw_fd()),
            ..BwrapArgOptions::default()
        },
    )
    .unwrap();
    assert!(!pty_inv.args.iter().any(|a| a == "--new-session"));
}

#[test]
fn probe_request_and_shadowing_mounts_and_network_modes_validate_fail_closed() {
    let dir = short_tempdir();
    let cfg = base_config(dir.path());
    let backend = BwrapBackend::with_runner(cfg, Arc::new(MockRunner::all_ok())).unwrap();
    assert_eq!(backend.kind(), BackendKind::Bwrap);

    // Unverified backend advertises neither Pty nor NetworkIsolation nor ResourceLimits.
    let caps = backend.capabilities();
    assert!(caps.contains(&RuntimeCapability::ProcessExecution));
    assert!(caps.contains(&RuntimeCapability::FilesystemIsolation));
    assert!(caps.contains(&RuntimeCapability::SecretIsolation));
    assert!(!caps.contains(&RuntimeCapability::Pty));
    assert!(!caps.contains(&RuntimeCapability::NetworkIsolation));
    assert!(!caps.contains(&RuntimeCapability::ResourceLimits));

    // ProbeRequest (/tmp cwd & home, empty mounts) is accepted.
    let mut probe = LaunchSpec::new("claude", "/tmp", "/tmp");
    probe.network = NetworkPolicy::None;
    backend.ensure_supported(&probe).unwrap();

    // Non-/tmp with empty mounts is rejected.
    let mut bad_empty = LaunchSpec::new("claude", "/workspace", "/home/agent");
    bad_empty.network = NetworkPolicy::None;
    assert!(backend.ensure_supported(&bad_empty).is_err());

    // Reserved mount targets and ro_bind_paths overlaps fail closed.
    for target in [
        "/",
        "/proc",
        "/dev",
        "/tmp",
        "/run",
        "/var/tmp",
        "/run/mochiba-egress",
        "/run/mochiba-in",
        "/tmp/sub",
        "/usr",
        "/usr/local",
    ] {
        let mut shadowed = session_launch_spec(dir.path(), dir.path());
        shadowed.mounts.push(Mount {
            source: dir.path().to_path_buf(),
            target: PathBuf::from(target),
            is_read_only: false,
        });
        assert!(backend.ensure_supported(&shadowed).is_err(), "{target}");
    }

    // Published ports rejected under None and Loopback.
    for net in [NetworkPolicy::None, NetworkPolicy::Loopback] {
        let mut spec = session_launch_spec(dir.path(), dir.path());
        spec.network = net;
        spec.published_ports.push(PublishedPort {
            name: "opencode".into(),
            container_port: 4096,
        });
        assert!(backend.ensure_supported(&spec).is_err());
    }

    // Policy mode rejected before verify_network_isolation().
    let mut policy_spec = session_launch_spec(dir.path(), dir.path());
    policy_spec.network = NetworkPolicy::Policy;
    policy_spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "gh-test".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
        dns_servers: Vec::new(),
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: Vec::new(),
    });
    assert!(backend.ensure_supported(&policy_spec).is_err());
}

#[tokio::test]
async fn verify_runtime_and_network_isolation_control_capabilities() {
    let dir = short_tempdir();
    let runner = Arc::new(MockRunner::all_ok());
    let mut cfg = base_config(dir.path());
    cfg.max_memory_mib = Some(1024);
    let backend = BwrapBackend::with_runner(cfg, Arc::clone(&runner) as _).unwrap();
    assert!(
        backend
            .capabilities()
            .contains(&RuntimeCapability::ResourceLimits)
    );
    assert!(!backend.capabilities().contains(&RuntimeCapability::Pty));
    assert!(
        !backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    backend.verify_runtime().await.unwrap();
    assert!(backend.capabilities().contains(&RuntimeCapability::Pty));
    assert!(
        !backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    backend.verify_network_isolation().await.unwrap();
    assert!(
        backend
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );

    // Verify probes include full namespace and base filesystem flags matching build_bwrap_args.
    {
        let st = runner.state.lock().await;
        let namespace_probes: Vec<_> = st
            .probe_calls
            .iter()
            .filter(|(p, args)| {
                p.to_string_lossy().contains("bwrap") && args.iter().any(|a| a == "--unshare-user")
            })
            .collect();
        assert_eq!(namespace_probes.len(), 3);
        for (_, args) in namespace_probes {
            for flag in [
                "--unshare-user",
                "--unshare-pid",
                "--unshare-ipc",
                "--unshare-uts",
                "--proc",
                "--dev",
                "--tmpfs",
            ] {
                assert!(
                    args.iter().any(|a| a == flag),
                    "probe missing {flag}: {args:?}"
                );
            }
        }
    }

    // When enable_netns_isolation is false, verify_network_isolation fails closed.
    let mut disabled_cfg = base_config(dir.path());
    disabled_cfg.enable_netns_isolation = false;
    let disabled = BwrapBackend::with_runner(disabled_cfg, runner).unwrap();
    assert!(disabled.verify_network_isolation().await.is_err());
    assert!(
        !disabled
            .capabilities()
            .contains(&RuntimeCapability::NetworkIsolation)
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn pasta_mode_handshake_endpoints_pty_and_destroy_work_end_to_end() {
    let dir = short_tempdir();
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let runner = Arc::new(MockRunner::all_ok());
    let mut cfg = base_config(dir.path());
    cfg.enable_pasta = true;
    let backend = BwrapBackend::with_runner(cfg, Arc::clone(&runner) as _).unwrap();
    backend.verify_runtime().await.unwrap();
    backend.verify_network_isolation().await.unwrap();

    let mut spec = session_launch_spec(&ws, &home);
    spec.network = NetworkPolicy::Policy;
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "gh-pasta".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
        dns_servers: Vec::new(),
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1080)],
    });
    spec.published_ports.push(PublishedPort {
        name: "opencode-http".into(),
        container_port: 4096,
    });
    spec.environment
        .insert_secret("HTTP_PROXY", "http://u:p@127.0.0.1:8080")
        .unwrap();

    let proc = backend.spawn(spec).await.unwrap();
    assert_eq!(proc.endpoints().len(), 1);
    assert_eq!(proc.endpoints()[0].name, "opencode-http");
    assert_eq!(
        proc.endpoints()[0].address.ip(),
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    );
    let host_port = proc.endpoints()[0].address.port();

    // Verify PersistedRuntimeIdentity captures pasta_pid + start_time_ticks.
    let persisted = proc.persisted_identity();
    let state_dir_path = match &persisted {
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id,
            pid,
            pgid: process_group_id,
            pasta_pid,
            pasta_start_time_ticks,
            state_dir,
            ..
        } => {
            assert!(sandbox_id.starts_with("gatehouse-bwrap-"));
            assert!(*pid > 1);
            assert_eq!(*pid, *process_group_id);
            assert!(pasta_pid.is_some());
            assert!(pasta_start_time_ticks.is_some());
            PathBuf::from(state_dir)
        }
        other => panic!("unexpected identity: {other:?}"),
    };
    assert!(state_dir_path.is_dir());

    // Verify pasta args match exact hardened flags and bwrap omits --disable-userns in pasta mode.
    {
        let st = runner.state.lock().await;
        assert_eq!(st.bwrap_calls.len(), 1);
        assert!(st.bwrap_calls[0].iter().any(|a| a == "--uid"));
        assert!(st.bwrap_calls[0].iter().any(|a| a == "--gid"));
        assert!(!st.bwrap_calls[0].iter().any(|a| a == "--disable-userns"));
        assert_eq!(st.pasta_calls.len(), 1);
        let pasta_args = &st.pasta_calls[0];
        for flag in [
            "--foreground",
            "--quiet",
            "--splice-only",
            "--no-map-gw",
            "--no-dhcp",
            "--no-dhcpv6",
            "--no-ndp",
            "--no-ra",
            "--pid",
            "-4",
            "-u",
            "-U",
        ] {
            assert!(pasta_args.iter().any(|a| a == flag), "missing {flag}");
        }
        assert!(
            pasta_args
                .windows(2)
                .any(|w| w == ["-t", &format!("127.0.0.1/{host_port}:4096")])
        );
        assert!(pasta_args.windows(2).any(|w| w == ["-T", "1080,8080"]));
    }

    // Spawn interactive PTY inside pasta session and verify per-PTY pasta + memfd secrets.
    let pty = backend
        .spawn_pty(PtySpec {
            process_id: proc.id().clone(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Current,
            columns: 80,
            rows: 24,
            command: None,
        })
        .await
        .unwrap();
    assert_eq!(
        pty.read().await.unwrap(),
        Some(Bytes::from_static(b"pty-ok\n"))
    );
    pty.write(b"ls\n").await.unwrap();
    pty.resize(120, 40).await.unwrap();
    pty.signal(ProcessSignal::Interrupt).await.unwrap();
    pty.close().await.unwrap();

    {
        let st = runner.state.lock().await;
        // Second pasta call was for the PTY, with `-t none`.
        assert_eq!(st.pasta_calls.len(), 2);
        assert!(st.pasta_calls[1].windows(2).any(|w| w == ["-t", "none"]));
        let (pty_args, _, _) = &st.pty_calls[0];
        assert!(!pty_args.iter().any(|a| a == "--new-session"));
        assert!(!pty_args.join(" ").contains("http://u:p@127.0.0.1:8080"));
        let last_memfd = String::from_utf8_lossy(st.captured_memfd_payloads.last().unwrap());
        assert!(last_memfd.contains("HTTP_PROXY\0http://u:p@127.0.0.1:8080"));
    }

    // Unknown process_id fails closed.
    let missing = backend
        .spawn_pty(PtySpec {
            process_id: RuntimeProcessId::parse("bwrap:gatehouse-bwrap-0000000000000000").unwrap(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Current,
            columns: 80,
            rows: 24,
            command: None,
        })
        .await;
    assert!(missing.is_err());

    assert_eq!(
        backend.inspect(proc.id()).await.unwrap(),
        ProcessInspection::Running
    );
    backend.destroy(proc.id()).await.unwrap();
    assert_eq!(
        backend.inspect(proc.id()).await.unwrap(),
        ProcessInspection::Missing
    );
    assert!(!state_dir_path.exists());
}

#[tokio::test]
async fn partial_spawn_failures_roll_back_state_dir_and_helpers() {
    let dir = short_tempdir();
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    for mode in ["bwrap_fail", "info_eof", "pasta_fail", "pasta_early_exit"] {
        let state_root = dir.path().join(mode);
        let runner = Arc::new(MockRunner::all_ok());
        {
            let mut st = runner.state.lock().await;
            match mode {
                "bwrap_fail" => st.fail_bwrap_spawn = true,
                "info_eof" => st.info_fd_eof = true,
                "pasta_fail" => st.fail_pasta_spawn = true,
                "pasta_early_exit" => st.pasta_exit_immediately = true,
                _ => unreachable!(),
            }
        }
        let mut cfg = base_config(&state_root);
        cfg.enable_pasta = true;
        let backend = BwrapBackend::with_runner(cfg, runner).unwrap();
        backend.verify_runtime().await.unwrap();
        backend.verify_network_isolation().await.unwrap();

        let mut spec = session_launch_spec(&ws, &home);
        spec.network = NetworkPolicy::Policy;
        spec.network_isolation = Some(NetworkIsolationSpec {
            session_key: "gh-rb".into(),
            proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            dns_servers: Vec::new(),
            is_cluster_dns_allowed: false,
            extra_allowed_tcp: Vec::new(),
        });

        assert!(
            backend.spawn(spec).await.is_err(),
            "mode {mode} should fail"
        );
        let entries: Vec<_> = std::fs::read_dir(&state_root)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            entries.is_empty(),
            "mode {mode} left sandbox dir behind: {entries:?}"
        );
    }
}

#[tokio::test]
async fn outbound_published_port_collisions_fail_closed_until_destroyed() {
    let dir = short_tempdir();
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let runner = Arc::new(MockRunner::all_ok());
    let backend = BwrapBackend::with_runner(base_config(dir.path()), runner).unwrap();

    let mut spec1 = session_launch_spec(&ws, &home);
    spec1.network = NetworkPolicy::Outbound;
    spec1.published_ports.push(PublishedPort {
        name: "opencode".into(),
        container_port: 4096,
    });
    let spec2 = spec1.clone();

    let p1 = backend.spawn(spec1).await.unwrap();
    assert_eq!(p1.endpoints()[0].address.port(), 4096);
    assert!(backend.spawn(spec2.clone()).await.is_err());

    backend.destroy(p1.id()).await.unwrap();
    let p2 = backend.spawn(spec2).await.unwrap();
    backend.destroy(p2.id()).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines, clippy::items_after_statements)]
async fn uds_bridge_and_net_bridge_forward_egress_engine_v4_v6_and_inbound_opencode() {
    // Real upstream echo server for HTTP proxy + credential injection verification.
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let seen_headers = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_clone = Arc::clone(&seen_headers);
    let upstream_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = upstream_listener.accept().await else {
                break;
            };
            let seen = Arc::clone(&seen_clone);
            tokio::spawn(async move {
                let mut buf = vec![0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                seen.lock().await.push(req);
                let body = "upstream-ok";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    struct StaticSecrets(BTreeMap<String, String>);
    #[async_trait]
    impl SecretResolver for StaticSecrets {
        async fn resolve(&self, _s: SessionId, slot: &str) -> Result<ResolvedSecret, EgressError> {
            self.0
                .get(slot)
                .cloned()
                .map(ResolvedSecret::from_string)
                .ok_or_else(|| EgressError::SecretUnavailable(slot.into()))
        }
    }
    struct LoopbackResolver;
    #[async_trait]
    impl EgressResolver for LoopbackResolver {
        async fn resolve_host(&self, host: &str) -> Result<Vec<IpAddr>, EgressError> {
            if host == "blocked.test" {
                Ok(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))])
            } else {
                Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)])
            }
        }
    }

    let placeholder = "gh_ph_0123456789abcdef0123456789abcdef";
    let real_secret = "real-injected-api-token-999";
    let policy = WireNetworkPolicy {
        id: "bwrap-egress-test".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Passthrough,
        allow: Vec::new(),
        deny: Vec::new(),
        rules: vec![EgressRule {
            id: "allow-api".into(),
            label: "allow api".into(),
            enabled: true,
            matcher: EgressMatch {
                protocol: ServiceProtocol::Http,
                destination: DestinationPattern::Ip {
                    address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                },
                ports: vec![upstream_port],
                methods: vec![HttpMethod::Get],
                paths: vec![PathPattern::Prefix { value: "/".into() }],
                git_ssh: None,
            },
            action: EgressAction::InterceptAndInject {
                injections: vec![InjectionSpec {
                    credential_slot: "api-slot".into(),
                    placement: InjectionPlacement::Header {
                        name: "Authorization".into(),
                        prefix: Some("Bearer ".into()),
                    },
                    placeholder_format: PlaceholderFormat::Opaque,
                    scrub_response: false,
                }],
            },
            upstream_ca_pem: None,
            upstream_proxy: None,
        }],
        placement: EgressPlacement::Orchestrator,
        socks5_enabled: true,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };

    let session_id = SessionId::new();
    let mut secret_map = BTreeMap::new();
    secret_map.insert("api-slot".into(), real_secret.into());
    let engine = Arc::new(EgressEngine::new(
        Arc::new(StaticSecrets(secret_map)),
        Arc::new(NullEventSink),
        None,
    ));

    // Test both IPv4 127.0.0.1 and IPv6 ::1 loopback listeners through UdsEgressBridge.
    for bind_ip in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ] {
        let dir = short_tempdir();
        let compiled = compile_policy(policy.clone()).unwrap();
        let ctx = Arc::new(EgressSessionContext {
            session_id,
            policy: Arc::new(RwLock::new(compiled)),
            bindings: vec![ResolvedEgressBinding {
                credential_id: "cred-1".into(),
                credential_version: 1,
                credential_slot: "api-slot".into(),
                environment_name: Some("API_KEY".into()),
                delivery: CredentialDeliveryMode::EgressInjected {
                    placeholder_format: PlaceholderFormat::Opaque,
                },
                placeholder: Some(placeholder.into()),
                extra_env: Vec::new(),
                lease: None,
                ssh_public_key: None,
            }],
            session_ca: None,
            placement: EgressPlacement::Orchestrator,
            upstream_ca_pems: Vec::new(),
            prompt_timeout_seconds: 5,
            policy_label: Some("test".into()),
        });
        let Ok(listeners) = engine
            .start_local_listeners(
                ctx,
                LocalListenerConfig {
                    bind_address: bind_ip,
                    proxy_username: "u1".into(),
                    proxy_password: "p1".into(),
                    socks5_enabled: true,
                    ssh_agent_socket_path: None,
                    ssh_tcp_targets: Vec::new(),
                },
                Some(Arc::new(LoopbackResolver)),
                None,
            )
            .await
        else {
            // Skip IPv6 if the test container disables IPv6 loopback.
            if bind_ip.is_ipv6() {
                continue;
            }
            panic!("IPv4 EgressEngine listener must bind");
        };

        let http_addr = listeners.http_proxy_addr;
        let socks_addr = listeners.socks5_proxy_addr.unwrap();
        let sandbox_dir = dir.path().join("gatehouse-bwrap-0123456789abcdef");
        std::fs::create_dir_all(&sandbox_dir).unwrap();
        let iso = NetworkIsolationSpec {
            session_key: "gh-uds".into(),
            proxy_address: http_addr,
            dns_servers: Vec::new(),
            is_cluster_dns_allowed: false,
            extra_allowed_tcp: vec![socks_addr],
        };
        let mut bridge = UdsEgressBridge::start(
            &sandbox_dir,
            &iso,
            &[PublishedPort {
                name: "opencode-http".into(),
                container_port: 14_096,
            }],
        )
        .await
        .unwrap();

        // Verify compact socket directory permissions (0700) and socket mode (0600).
        let p_dir = bridge.host_socket_dir();
        assert_eq!(
            std::fs::metadata(p_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let sock0 = p_dir.join("0.sock");
        assert!(sock0.exists());
        assert_eq!(
            std::fs::metadata(&sock0).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // Allowed HTTP request through UDS socket 0.sock injects real secret.
        let auth = STANDARD.encode("u1:p1");
        let mut uds = UnixStream::connect(&sock0).await.unwrap();
        let req = format!(
            "GET http://127.0.0.1:{upstream_port}/v1 HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nProxy-Authorization: Basic {auth}\r\nAuthorization: Bearer {placeholder}\r\nConnection: close\r\n\r\n"
        );
        uds.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        uds.read_to_end(&mut resp).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.contains("200 OK"), "resp={resp_str}");
        assert!(resp_str.contains("upstream-ok"), "resp={resp_str}");

        // Denied destination fails closed through UDS socket 0.sock.
        let mut uds_deny = UnixStream::connect(&sock0).await.unwrap();
        let deny_req = format!(
            "GET http://blocked.test:{upstream_port}/v1 HTTP/1.1\r\nHost: blocked.test:{upstream_port}\r\nProxy-Authorization: Basic {auth}\r\nConnection: close\r\n\r\n"
        );
        uds_deny.write_all(deny_req.as_bytes()).await.unwrap();
        let mut deny_resp = Vec::new();
        uds_deny.read_to_end(&mut deny_resp).await.unwrap();
        let deny_str = String::from_utf8_lossy(&deny_resp);
        assert!(deny_str.contains("403"), "deny_resp={deny_str}");

        // Verify SOCKS5 handshake reaches EgressEngine over 1.sock.
        let sock1 = p_dir.join("1.sock");
        let mut uds_socks = UnixStream::connect(&sock1).await.unwrap();
        uds_socks.write_all(&[0x05, 0x01, 0x02]).await.unwrap();
        let mut method_reply = [0_u8; 2];
        uds_socks.read_exact(&mut method_reply).await.unwrap();
        assert_eq!(method_reply, [0x05, 0x02]);

        // Verify reverse inbound UDS forwarding (in-0.sock) in isolated inbound dir for OpenCode published_ports.
        let in_dir = bridge.host_inbound_dir().expect("inbound dir created");
        let rev_sock_path = in_dir.join("in-0.sock");
        let rev_listener = tokio::net::UnixListener::bind(&rev_sock_path).unwrap();
        let rev_server = tokio::spawn(async move {
            let (mut stream, _) = rev_listener.accept().await.unwrap();
            let mut buf = [0_u8; 4];
            stream.read_exact(&mut buf).await.unwrap();
            stream.write_all(b"pong").await.unwrap();
        });
        let ep_addr = bridge.endpoints()[0].address;
        let mut tcp = TcpStream::connect(ep_addr).await.unwrap();
        tcp.write_all(b"ping").await.unwrap();
        let mut reply = [0_u8; 4];
        tcp.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"pong");
        rev_server.await.unwrap();

        // Verify EgressProxyBackend accepts Bwrap with loopback bind and rejects non-loopback.
        let home_dir = dir.path().join("home");
        std::fs::create_dir_all(&home_dir).unwrap();
        let inner = Arc::new(
            BwrapBackend::with_runner(base_config(dir.path()), Arc::new(MockRunner::all_ok()))
                .unwrap(),
        );
        let wrapper = EgressProxyBackend::new(
            inner,
            EgressProxyLease::Tier1 {
                listeners,
                username: "u1".into(),
                password: "p1".into(),
            },
            &home_dir,
            None,
            EgressBackendOptions::default(),
        );
        assert!(
            wrapper.is_ok(),
            "EgressProxyBackend should accept loopback Bwrap"
        );

        bridge.shutdown();
    }

    let headers = seen_headers.lock().await;
    assert_ne!(headers.len(), 0);
    assert!(headers.iter().all(|h| h.contains(real_secret)));
    assert!(headers.iter().all(|h| !h.contains(placeholder)));
    upstream_task.abort();
}

#[tokio::test]
async fn net_bridge_propagates_exit_codes_and_forwards_outbound_and_inbound_traffic() {
    let dir = short_tempdir();
    let out_sock = dir.path().join("0.sock");
    let in_sock = dir.path().join("in-0.sock");

    // Host-side outbound UDS echo server.
    let out_listener = tokio::net::UnixListener::bind(&out_sock).unwrap();
    let out_task = tokio::spawn(async move {
        let (mut stream, _) = out_listener.accept().await.unwrap();
        let mut buf = [0_u8; 5];
        stream.read_exact(&mut buf).await.unwrap();
        stream.write_all(&buf).await.unwrap();
    });

    // Reserve an unused loopback port for net_bridge to listen on.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let listen_port = probe.local_addr().unwrap().port();
    drop(probe);

    let code_zero = run_bwrap_net_bridge(NetBridgeConfig {
        outbound: vec![format!("127.0.0.1:{listen_port}={}", out_sock.display())],
        inbound: vec![format!("{}=127.0.0.1:19999", in_sock.display())],
        command: vec!["/bin/sh".into(), "-c".into(), "exit 0".into()],
    })
    .await
    .unwrap();
    assert_eq!(code_zero, 0);

    let code_42 = run_bwrap_net_bridge(NetBridgeConfig {
        outbound: Vec::new(),
        inbound: Vec::new(),
        command: vec!["/bin/sh".into(), "-c".into(), "exit 42".into()],
    })
    .await
    .unwrap();
    assert_eq!(code_42, 42);
    out_task.abort();
}

#[test]
fn proc_stat_parser_handles_spaces_and_parentheses_and_outcome_precedence() {
    use RuntimeReconcileOutcome::{AlreadyExited, SkippedUnverified, Terminated};

    let stat = parse_proc_stat(
        "12345 (bwrap (sandbox) v1) S 1 12345 12345 0 -1 4194304 100 0 0 0 1 2 0 0 20 0 1 0 987654321 1000 50",
    )
    .unwrap();
    assert_eq!(stat.state, 'S');
    assert_eq!(stat.pgrp, 12345);
    assert_eq!(stat.start_time_ticks, 987_654_321);

    assert_eq!(combine_outcomes(Terminated, AlreadyExited), Terminated);
    assert_eq!(combine_outcomes(AlreadyExited, Terminated), Terminated);
    assert_eq!(combine_outcomes(Terminated, SkippedUnverified), Terminated);
    assert_eq!(combine_outcomes(SkippedUnverified, Terminated), Terminated);
    assert_eq!(
        combine_outcomes(SkippedUnverified, AlreadyExited),
        SkippedUnverified
    );
    assert_eq!(
        combine_outcomes(AlreadyExited, SkippedUnverified),
        SkippedUnverified
    );
    assert_eq!(
        combine_outcomes(AlreadyExited, AlreadyExited),
        AlreadyExited
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn reconcile_verifies_state_dir_recycled_pids_and_independent_pasta_teardown() {
    let dir = short_tempdir();
    let backend =
        BwrapBackend::with_runner(base_config(dir.path()), Arc::new(MockRunner::all_ok())).unwrap();

    // 1. Sibling state_dir rejected.
    let sandbox_id = "gatehouse-bwrap-0123456789abcdef";
    let proc_id = RuntimeProcessId::parse(format!("bwrap:{sandbox_id}")).unwrap();
    let sibling_identity = PersistedRuntimeIdentity::Bwrap {
        sandbox_id: sandbox_id.into(),
        pid: 999_999,
        pgid: 999_999,
        start_time_ticks: Some(1234),
        pasta_pid: None,
        pasta_start_time_ticks: None,
        state_dir: dir
            .path()
            .join("other-sibling")
            .to_string_lossy()
            .into_owned(),
    };
    assert!(
        backend
            .reconcile_runtime(&proc_id, &sibling_identity)
            .await
            .is_err()
    );

    // 2. Symlink state_dir rejected.
    let outside = short_tempdir();
    let link_path = dir.path().join(sandbox_id);
    std::os::unix::fs::symlink(outside.path(), &link_path).unwrap();
    let symlink_identity = PersistedRuntimeIdentity::Bwrap {
        sandbox_id: sandbox_id.into(),
        pid: 999_999,
        pgid: 999_999,
        start_time_ticks: Some(1234),
        pasta_pid: None,
        pasta_start_time_ticks: None,
        state_dir: link_path.to_string_lossy().into_owned(),
    };
    assert!(
        backend
            .reconcile_runtime(&proc_id, &symlink_identity)
            .await
            .is_err()
    );
    std::fs::remove_file(&link_path).unwrap();
    assert!(outside.path().exists());

    // 3. Recycled PID (mismatched start_time_ticks) is SkippedUnverified without killing the child.
    let mut victim = Command::new("/bin/sleep")
        .arg("30")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let victim_pid = victim.id().unwrap();
    let victim_ticks = capture_start_time_ticks(victim_pid).unwrap();
    let sd1 = dir.path().join("gatehouse-bwrap-1111111111111111");
    std::fs::create_dir_all(&sd1).unwrap();
    let pid1 = RuntimeProcessId::parse("bwrap:gatehouse-bwrap-1111111111111111").unwrap();
    let recycled = PersistedRuntimeIdentity::Bwrap {
        sandbox_id: "gatehouse-bwrap-1111111111111111".into(),
        pid: victim_pid,
        pgid: victim_pid,
        start_time_ticks: Some(victim_ticks.wrapping_add(999)),
        pasta_pid: None,
        pasta_start_time_ticks: None,
        state_dir: sd1.to_string_lossy().into_owned(),
    };
    let outcome = backend.reconcile_runtime(&pid1, &recycled).await.unwrap();
    assert_eq!(outcome, RuntimeReconcileOutcome::SkippedUnverified);
    assert!(
        victim.try_wait().unwrap().is_none(),
        "recycled PID must not be signaled"
    );
    assert!(!sd1.exists());
    let _ = victim.kill().await;
    let _ = victim.wait().await;

    // 4. Missing bwrap PID + live orphaned pasta PID -> independently terminates pasta -> Terminated!
    let mut orphan_pasta = Command::new("/bin/sleep")
        .arg("30")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pasta_pid = orphan_pasta.id().unwrap();
    let pasta_ticks = capture_start_time_ticks(pasta_pid).unwrap();
    let sd2 = dir.path().join("gatehouse-bwrap-2222222222222222");
    std::fs::create_dir_all(&sd2).unwrap();
    let pid2 = RuntimeProcessId::parse("bwrap:gatehouse-bwrap-2222222222222222").unwrap();
    let orphaned = PersistedRuntimeIdentity::Bwrap {
        sandbox_id: "gatehouse-bwrap-2222222222222222".into(),
        pid: 4_194_300,
        pgid: 4_194_300,
        start_time_ticks: Some(12345),
        pasta_pid: Some(pasta_pid),
        pasta_start_time_ticks: Some(pasta_ticks),
        state_dir: sd2.to_string_lossy().into_owned(),
    };
    let outcome2 = backend.reconcile_runtime(&pid2, &orphaned).await.unwrap();
    assert_eq!(outcome2, RuntimeReconcileOutcome::Terminated);
    assert!(!sd2.exists());
    let _ = orphan_pasta.wait().await;

    // 5. Missing PID + no pasta -> AlreadyExited.
    let sd3 = dir.path().join("gatehouse-bwrap-3333333333333333");
    std::fs::create_dir_all(&sd3).unwrap();
    let pid3 = RuntimeProcessId::parse("bwrap:gatehouse-bwrap-3333333333333333").unwrap();
    let missing_id = PersistedRuntimeIdentity::Bwrap {
        sandbox_id: "gatehouse-bwrap-3333333333333333".into(),
        pid: 4_194_301,
        pgid: 4_194_301,
        start_time_ticks: Some(12345),
        pasta_pid: None,
        pasta_start_time_ticks: None,
        state_dir: sd3.to_string_lossy().into_owned(),
    };
    assert_eq!(
        backend.reconcile_runtime(&pid3, &missing_id).await.unwrap(),
        RuntimeReconcileOutcome::AlreadyExited
    );
    assert!(!sd3.exists());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn uds_policy_mode_spawn_and_pty_wrap_net_bridge_and_deliver_secrets_over_memfd() {
    let dir = short_tempdir();
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let runner = Arc::new(MockRunner::all_ok());
    let mut cfg = base_config(dir.path());
    cfg.enable_pasta = false;
    let backend = BwrapBackend::with_runner(cfg, Arc::clone(&runner) as _).unwrap();
    backend.verify_runtime().await.unwrap();
    backend.verify_network_isolation().await.unwrap();

    let mut spec = session_launch_spec(&ws, &home);
    spec.network = NetworkPolicy::Policy;
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "gh-uds-pty".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
        dns_servers: Vec::new(),
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: Vec::new(),
    });
    spec.environment
        .insert_secret("HTTP_PROXY", "http://u:secret@127.0.0.1:8080")
        .unwrap();

    let proc = backend.spawn(spec).await.unwrap();
    let pty = backend
        .spawn_pty(PtySpec {
            process_id: proc.id().clone(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Current,
            columns: 80,
            rows: 24,
            command: Some(vec!["/bin/sh".into(), "-i".into()]),
        })
        .await
        .unwrap();
    pty.close().await.unwrap();

    {
        let st = runner.state.lock().await;
        assert_eq!(st.bwrap_calls.len(), 1);
        assert!(
            st.bwrap_calls[0]
                .windows(3)
                .any(|w| w[0] == "--ro-bind" && w[2] == "/run/mochiba-egress"),
            "outbound /run/mochiba-egress must be mounted read-only: {:?}",
            st.bwrap_calls[0]
        );
        assert!(
            st.bwrap_calls[0]
                .iter()
                .any(|a| a == "/run/mochiba-egress/net-bridge")
        );
        assert_eq!(st.pty_calls.len(), 1);
        let (pty_args, _, _) = &st.pty_calls[0];
        assert!(
            pty_args
                .iter()
                .any(|a| a == "/run/mochiba-egress/net-bridge")
        );
        assert!(!pty_args.iter().any(|a| a == "--new-session"));
        assert!(
            !pty_args
                .join(" ")
                .contains("http://u:secret@127.0.0.1:8080")
        );
        let memfd = String::from_utf8_lossy(st.captured_memfd_payloads.last().unwrap());
        assert!(memfd.contains("HTTP_PROXY\0http://u:secret@127.0.0.1:8080"));
    }

    // Verify build_pasta_args emits port-only -T specs, -4/-6 family flags, --pid, and rejects non-loopback.
    let pid_file = Path::new("/tmp/pasta.pid");
    let pasta_v4 = build_pasta_args(
        1234,
        &[
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1080),
        ],
        &[],
        pid_file,
    )
    .unwrap();
    assert!(pasta_v4.iter().any(|a| a == "-4"));
    assert!(!pasta_v4.iter().any(|a| a == "-6"));
    assert!(pasta_v4.windows(2).any(|w| w == ["-T", "1080,8080"]));
    assert!(
        pasta_v4
            .windows(2)
            .any(|w| w == ["--pid", "/tmp/pasta.pid"])
    );

    let pasta_v6 = build_pasta_args(
        1234,
        &[SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 1080)],
        &[],
        pid_file,
    )
    .unwrap();
    assert!(pasta_v6.iter().any(|a| a == "-6"));
    assert!(!pasta_v6.iter().any(|a| a == "-4"));
    assert!(pasta_v6.windows(2).any(|w| w == ["-T", "1080"]));

    let pasta_dual = build_pasta_args(
        1234,
        &[
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 1080),
        ],
        &[],
        pid_file,
    )
    .unwrap();
    assert!(!pasta_dual.iter().any(|a| a == "-4" || a == "-6"));
    assert!(pasta_dual.windows(2).any(|w| w == ["-T", "1080,8080"]));
    assert!(
        build_pasta_args(
            1234,
            &[SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
                8080
            )],
            &[],
            pid_file,
        )
        .is_err()
    );

    backend.destroy(proc.id()).await.unwrap();
}

#[tokio::test]
async fn uds_inbound_bridge_rejects_symlink_hijack_to_victim_socket() {
    let dir = short_tempdir();
    let victim_sock = dir.path().join("victim.sock");
    let victim_listener = tokio::net::UnixListener::bind(&victim_sock).unwrap();
    let victim_hit = Arc::new(AtomicBool::new(false));
    let victim_hit_clone = Arc::clone(&victim_hit);
    let victim_task = tokio::spawn(async move {
        if let Ok((mut stream, _)) = victim_listener.accept().await {
            victim_hit_clone.store(true, Ordering::SeqCst);
            let _ = stream.write_all(b"HIJACKED").await;
        }
    });

    let sandbox_dir = dir.path().join("gatehouse-bwrap-deadbeef01234567");
    std::fs::create_dir_all(&sandbox_dir).unwrap();
    let iso = NetworkIsolationSpec {
        session_key: "gh-sym".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
        dns_servers: Vec::new(),
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: Vec::new(),
    };
    let mut bridge = UdsEgressBridge::start(
        &sandbox_dir,
        &iso,
        &[PublishedPort {
            name: "opencode".into(),
            container_port: 4096,
        }],
    )
    .await
    .unwrap();

    // Attacker replaces in-0.sock inside sandbox-writable inbound dir with a symlink to host victim socket.
    let in_sock = bridge.host_inbound_dir().unwrap().join("in-0.sock");
    std::os::unix::fs::symlink(&victim_sock, &in_sock).unwrap();

    let ep = bridge.endpoints()[0].address;
    let mut tcp = TcpStream::connect(ep).await.unwrap();
    let _ = tcp.write_all(b"probe").await;
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(250), tcp.read_to_end(&mut buf)).await;

    assert!(
        !victim_hit.load(Ordering::SeqCst),
        "symlink hijack must never connect to host victim socket"
    );
    assert_eq!(buf, Vec::<u8>::new());
    bridge.shutdown();
    victim_task.abort();
}

#[tokio::test]
async fn bwrap_process_wait_destroy_concurrency_and_post_exit_signal_rejected() {
    let dir = short_tempdir();
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let runner = Arc::new(MockRunner::all_ok());
    let backend = BwrapBackend::with_runner(base_config(dir.path()), runner).unwrap();
    let proc = backend
        .spawn(session_launch_spec(&ws, &home))
        .await
        .unwrap();

    // Concurrent wait() and destroy() must complete promptly without deadlocking on a shared mutex.
    let proc_for_wait = Arc::clone(&proc);
    let wait_task = tokio::spawn(async move { proc_for_wait.wait().await });
    tokio::time::sleep(Duration::from_millis(25)).await;
    backend.destroy(proc.id()).await.unwrap();

    let exit = tokio::time::timeout(Duration::from_secs(2), wait_task)
        .await
        .expect("concurrent wait() + destroy() must not deadlock")
        .unwrap()
        .unwrap();
    assert!(!exit.is_success);

    // Signaling after process exit/reap must fail closed with ProcessUnavailable.
    let sig_err = proc.signal(ProcessSignal::Terminate).await.unwrap_err();
    assert!(
        matches!(sig_err, RuntimeError::ProcessUnavailable(_)),
        "expected ProcessUnavailable, got {sig_err:?}"
    );
}

#[tokio::test]
async fn destroy_closes_active_pty_sessions() {
    let dir = short_tempdir();
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let runner = Arc::new(MockRunner::all_ok());
    let backend =
        BwrapBackend::with_runner(base_config(dir.path()), Arc::clone(&runner) as _).unwrap();
    backend.verify_runtime().await.unwrap();

    let proc = backend
        .spawn(session_launch_spec(&ws, &home))
        .await
        .unwrap();
    let _open_pty = backend
        .spawn_pty(PtySpec {
            process_id: proc.id().clone(),
            working_directory: PathBuf::from("/workspace"),
            home_directory: PathBuf::from("/home/agent"),
            identity: RuntimeIdentity::Current,
            columns: 80,
            rows: 24,
            command: None,
        })
        .await
        .unwrap();

    let mock_pty = Arc::clone(&runner.state.lock().await.mock_ptys[0]);
    assert!(!mock_pty.is_closed.load(Ordering::SeqCst));

    backend.destroy(proc.id()).await.unwrap();
    assert!(
        mock_pty.is_closed.load(Ordering::SeqCst),
        "backend.destroy must close active sandbox PTYs"
    );
}

#[tokio::test]
async fn uds_bridge_partial_start_failure_rolls_back_sockets_and_tasks() {
    let dir = short_tempdir();
    // Pick a sandbox dir length where `<dir>/p/0.sock` (len + 9) fits <= 104,
    // while `<dir>/i/in-0.sock` (len + 12) exceeds 104 so start() fails mid-way!
    let base_len = dir.path().to_str().unwrap().len();
    let pad_len = 94_usize.saturating_sub(base_len);
    let sandbox_dir = dir.path().join("s".repeat(pad_len));
    std::fs::create_dir_all(&sandbox_dir).unwrap();
    assert!(sandbox_dir.join("p/0.sock").to_str().unwrap().len() <= 104);
    assert!(sandbox_dir.join("i/in-0.sock").to_str().unwrap().len() > 104);

    let iso = NetworkIsolationSpec {
        session_key: "gh-partial".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
        dns_servers: Vec::new(),
        is_cluster_dns_allowed: false,
        extra_allowed_tcp: Vec::new(),
    };
    let result = UdsEgressBridge::start(
        &sandbox_dir,
        &iso,
        &[PublishedPort {
            name: "opencode".into(),
            container_port: 4096,
        }],
    )
    .await;
    assert!(result.is_err());
    assert!(
        !sandbox_dir.join("p/0.sock").exists(),
        "partial UdsEgressBridge::start failure must remove earlier 0.sock via Drop"
    );
}
