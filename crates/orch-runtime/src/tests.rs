use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::Mutex;

use crate::{
    EnvironmentVariables, LaunchSpec, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId, ensure_process_terminated,
};

#[test]
fn environment_names_are_validated_at_insertion() {
    let mut environment = EnvironmentVariables::default();
    assert!(environment.insert_plain("VALID_NAME", "value").is_ok());
    assert!(environment.insert_plain("INVALID-NAME", "value").is_err());
}

#[test]
fn secret_debug_output_is_redacted() {
    let mut environment = EnvironmentVariables::default();
    environment.insert_secret("TOKEN", "do-not-print").unwrap();
    let output = format!("{environment:?}");
    assert!(!output.contains("do-not-print"));
    assert!(output.contains("REDACTED"));
}

#[test]
fn launch_requires_absolute_private_paths() {
    let spec = LaunchSpec::new("codex", PathBuf::from("relative"), "/private/home");
    assert!(matches!(
        spec.ensure_valid(),
        Err(RuntimeError::InvalidLaunch {
            field: "working_directory",
            ..
        })
    ));
}

#[test]
fn container_images_are_digest_pinned() {
    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.container_image = Some("gatehouse/harness:latest".to_owned());
    assert!(spec.ensure_valid().is_err());
    spec.container_image = Some(format!("gatehouse/harness@sha256:{}", "a".repeat(64)));
    assert!(spec.ensure_valid().is_ok());
}

#[test]
fn persisted_kubernetes_identity_validates_and_round_trips() {
    use crate::PersistedRuntimeIdentity;

    let valid = PersistedRuntimeIdentity::KubernetesPod {
        namespace: "gatehouse-sessions".into(),
        pod_name: "gatehouse-01960000000070008000000000000001".into(),
        pod_uid: "550e8400-e29b-41d4-a716-446655440000".into(),
        secret_name: Some("gatehouse-sec-01960000000070008000000000000001".into()),
        network_policy_name: Some("gatehouse-np-01960000000070008000000000000001".into()),
        workspace_secret_name: Some("gatehouse-ws-01960000000070008000000000000001".into()),
    };
    valid.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&valid).unwrap();
    let decoded: PersistedRuntimeIdentity = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, valid);

    for invalid in [
        PersistedRuntimeIdentity::KubernetesPod {
            namespace: "Bad_Namespace".into(),
            pod_name: "gatehouse-abc".into(),
            pod_uid: "uid-1".into(),
            secret_name: None,
            network_policy_name: None,
            workspace_secret_name: None,
        },
        PersistedRuntimeIdentity::KubernetesPod {
            namespace: "default".into(),
            pod_name: "foreign-pod".into(),
            pod_uid: "uid-1".into(),
            secret_name: None,
            network_policy_name: None,
            workspace_secret_name: None,
        },
        PersistedRuntimeIdentity::KubernetesPod {
            namespace: "default".into(),
            pod_name: "gatehouse-abc".into(),
            pod_uid: String::new(),
            secret_name: None,
            network_policy_name: None,
            workspace_secret_name: None,
        },
        PersistedRuntimeIdentity::KubernetesPod {
            namespace: "default".into(),
            pod_name: "gatehouse-abc".into(),
            pod_uid: "uid-1".into(),
            secret_name: Some("other-secret".into()),
            network_policy_name: None,
            workspace_secret_name: None,
        },
        PersistedRuntimeIdentity::KubernetesPod {
            namespace: "default".into(),
            pod_name: "gatehouse-abc".into(),
            pod_uid: "uid-1".into(),
            secret_name: None,
            network_policy_name: Some("foreign-np".into()),
            workspace_secret_name: None,
        },
    ] {
        assert!(invalid.ensure_valid().is_err());
    }
}

#[test]
fn firecracker_persisted_identity_validates_and_round_trips() {
    use crate::PersistedRuntimeIdentity;

    let valid = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: "gatehouse-fc-0123456789abcdef".to_owned(),
        pid: 4242,
        start_time_ticks: Some(123_456),
        api_socket: "/var/lib/mochiba/firecracker/gatehouse-fc-0123456789abcdef/api.sock"
            .to_owned(),
        artifact_dir: "/var/lib/mochiba/firecracker/gatehouse-fc-0123456789abcdef".to_owned(),
        tap_name: Some("ghfc01234567".to_owned()),
        firewall_handle: Some("nft:gh_01234567:ghfc01234567".to_owned()),
    };
    valid.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&valid).unwrap();
    let decoded: PersistedRuntimeIdentity = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, valid);

    let bad_pid = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: "gatehouse-fc-0123".to_owned(),
        pid: 1,
        start_time_ticks: Some(10),
        api_socket: "/tmp/api.sock".to_owned(),
        artifact_dir: "/tmp/vm".to_owned(),
        tap_name: None,
        firewall_handle: None,
    };
    assert!(bad_pid.ensure_valid().is_err());

    let bad_path = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: "gatehouse-fc-0123".to_owned(),
        pid: 100,
        start_time_ticks: Some(10),
        api_socket: "/tmp/../escape/api.sock".to_owned(),
        artifact_dir: "/tmp/vm".to_owned(),
        tap_name: None,
        firewall_handle: None,
    };
    assert!(bad_path.ensure_valid().is_err());

    let bad_tap = PersistedRuntimeIdentity::FirecrackerVm {
        vm_id: "gatehouse-fc-0123".to_owned(),
        pid: 100,
        start_time_ticks: Some(10),
        api_socket: "/tmp/vm/api.sock".to_owned(),
        artifact_dir: "/tmp/vm".to_owned(),
        tap_name: Some("interface-name-way-too-long".to_owned()),
        firewall_handle: None,
    };
    assert!(bad_tap.ensure_valid().is_err());
}

#[test]
fn bwrap_persisted_identity_validates_and_round_trips() {
    use crate::PersistedRuntimeIdentity;

    let valid = PersistedRuntimeIdentity::Bwrap {
        sandbox_id: "gatehouse-bwrap-0123456789abcdef".to_owned(),
        pid: 4242,
        pgid: 4242,
        start_time_ticks: Some(123_456),
        pasta_pid: Some(4243),
        pasta_start_time_ticks: Some(123_460),
        state_dir: "/var/lib/mochiba/bwrap/gatehouse-bwrap-0123456789abcdef".to_owned(),
    };
    valid.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&valid).unwrap();
    let decoded: PersistedRuntimeIdentity = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, valid);

    for invalid in [
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "foreign-123".to_owned(),
            pid: 4242,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "/tmp/bwrap/gatehouse-bwrap-123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-bad_char".to_owned(),
            pid: 4242,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "/tmp/bwrap/gatehouse-bwrap-123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 1,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "/tmp/bwrap/gatehouse-bwrap-0123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 4242,
            pgid: 1,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "/tmp/bwrap/gatehouse-bwrap-0123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 4242,
            pgid: 4243,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "/tmp/bwrap/gatehouse-bwrap-0123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 4242,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: Some(1),
            pasta_start_time_ticks: Some(11),
            state_dir: "/tmp/bwrap/gatehouse-bwrap-0123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 4242,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: Some(11),
            state_dir: "/tmp/bwrap/gatehouse-bwrap-0123".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 4242,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "relative/path".to_owned(),
        },
        PersistedRuntimeIdentity::Bwrap {
            sandbox_id: "gatehouse-bwrap-0123".to_owned(),
            pid: 4242,
            pgid: 4242,
            start_time_ticks: Some(10),
            pasta_pid: None,
            pasta_start_time_ticks: None,
            state_dir: "/tmp/../escape".to_owned(),
        },
    ] {
        assert!(invalid.ensure_valid().is_err());
    }
}

#[test]
fn isolation_spec_staged_workspace_ports_and_pty_validate() {
    use crate::{
        NetworkIsolationSpec, PtySpec, PublishedPort, RuntimeIdentity, StagedWorkspaceInput,
    };
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let mut spec = LaunchSpec::new("codex", "/workspace", "/home/agent");
    spec.network_isolation = Some(NetworkIsolationSpec {
        session_key: "sess-01".into(),
        proxy_address: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 8080),
        dns_servers: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))],
        is_cluster_dns_allowed: true,
        extra_allowed_tcp: vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3)),
            8443,
        )],
    });
    spec.proxy_ca_pem =
        Some("-----BEGIN CERTIFICATE-----\nABC\n-----END CERTIFICATE-----\n".into());
    spec.staged_workspace = Some(StagedWorkspaceInput::Bundle {
        path: PathBuf::from("/var/lib/mochiba/stage.bundle"),
        sha256: "a".repeat(64),
        commit: "b".repeat(40),
        canonical_url: "https://git.example.test/org/repo.git".into(),
    });
    spec.ensure_valid().unwrap();

    for idx in 0..9 {
        spec.published_ports.push(PublishedPort {
            name: format!("p{idx}"),
            container_port: u16::try_from(8000 + idx).unwrap(),
        });
    }
    assert!(spec.ensure_valid().is_err());

    let pty = PtySpec {
        process_id: RuntimeProcessId::parse("proc-1").unwrap(),
        working_directory: PathBuf::from("/workspace"),
        home_directory: PathBuf::from("/home/agent"),
        identity: RuntimeIdentity::Current,
        columns: 80,
        rows: 24,
        command: Some(vec!["/bin/sh".into(), "-i".into()]),
    };
    pty.ensure_valid().unwrap();

    let bad_pty = PtySpec { columns: 0, ..pty };
    assert!(bad_pty.ensure_valid().is_err());
}

#[tokio::test]
async fn termination_escalates_and_reaps_the_process() {
    let process = StubbornProcess {
        id: RuntimeProcessId::parse("test:stubborn").unwrap(),
        signals: Mutex::new(Vec::new()),
        is_killed: AtomicBool::new(false),
        is_stdin_closed: AtomicBool::new(false),
    };

    ensure_process_terminated(&process, Duration::from_millis(1))
        .await
        .unwrap();
    assert!(process.is_stdin_closed.load(Ordering::SeqCst));
    assert_eq!(
        *process.signals.lock().await,
        [ProcessSignal::Terminate, ProcessSignal::Kill]
    );
}

struct StubbornProcess {
    id: RuntimeProcessId,
    signals: Mutex<Vec<ProcessSignal>>,
    is_killed: AtomicBool,
    is_stdin_closed: AtomicBool,
}

#[async_trait]
impl RunningProcess for StubbornProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &[]
    }

    async fn write_stdin(&self, _bytes: &[u8]) -> Result<(), RuntimeError> {
        Ok(())
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        self.is_stdin_closed.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(None)
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(None)
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.signals.lock().await.push(signal);
        if signal == ProcessSignal::Kill {
            self.is_killed.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        while !self.is_killed.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        Ok(ProcessExit {
            code: None,
            signal: Some(9),
            is_success: false,
        })
    }
}
